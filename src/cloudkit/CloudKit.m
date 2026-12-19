#import "CloudKit.h"
#import <os/log.h>
#import <stdatomic.h>
#if TARGET_OS_OSX
#import <AppKit/AppKit.h>
#import <objc/runtime.h>
#endif

// Only signed development builds can opt in to an isolated delivery test.
// The same validated identifier selects the SQLite directory, history scope,
// subscription, and notification filter. Never reuse the regular zone.
NSString *todos_delivery_zone(void) {
    static NSString *zone;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        if (![[NSBundle.mainBundle objectForInfoDictionaryKey:@"TodosCloudKitEnvironment"]
                isEqual:@"Development"]) return;
        NSString *value = NSProcessInfo.processInfo.environment[@"TODOS_EXCHANGE_ID"];
        NSUUID *uuid = value ? [[NSUUID alloc] initWithUUIDString:value] : nil;
        if (uuid) zone = [@"TodosDelivery-" stringByAppendingString:uuid.UUIDString];
    });
    return zone;
}

static NSString *SubscriptionID(NSString *zone) {
    return [zone stringByAppendingString:@".changes"];
}

static atomic_bool Subscribed;
bool todos_delivery_subscribed(void) {
    return atomic_load(&Subscribed);
}

static void SubscriptionReady(CKRecordZoneID *zone) {
    if (![zone.zoneName isEqual:todos_delivery_zone()]) return;
    atomic_store(&Subscribed, true);
    fprintf(stderr, "DELIVERY_SUBSCRIBED zone=%s\n", zone.zoneName.UTF8String);
}
// The private zone contains a head, ciphertext batches and, after
// compaction, an encrypted snapshot at slot zero. No query indexes or CloudKit change tokens are needed.
static NSString *const ZoneName = @"TodosSyncV1";
static NSString *const HeadType = @"TodosHead";
static NSString *const BatchType = @"TodosBatch";
static const int64_t PageSize = 16;
// Leave space for record metadata. A full initial snapshot can easily be
// larger than the CloudKit record limit, even for an ordinary todo list.
static const NSUInteger InlineLimit = 512 * 1024;

static NSData *BatchData(CKRecord *batch) {
    NSData *bytes = batch[@"ciphertext"];
    CKAsset *asset = batch[@"ciphertextAsset"];
    if (asset) {
        if (bytes || ![asset isKindOfClass:CKAsset.class] || !asset.fileURL.isFileURL) return nil;
        // The downloaded file belongs to CloudKit. Copy it in this callback.
        return [NSData dataWithContentsOfURL:asset.fileURL];
    }
    return [bytes isKindOfClass:NSData.class] ? bytes : nil;
}

static void RemoveStagingFile(NSURL *url) {
    if (url) [[NSFileManager defaultManager] removeItemAtURL:url error:NULL];
}

static BOOL IsError(NSError *error, CKErrorCode code) {
    return [error.domain isEqualToString:CKErrorDomain] && error.code == code;
}

static BOOL IsConflict(NSError *error) {
    if (IsError(error, CKErrorServerRecordChanged)) return YES;
    if (!IsError(error, CKErrorPartialFailure)) return NO;
    NSDictionary *items = error.userInfo[CKPartialErrorsByItemIDKey];
    for (NSError *item in items.allValues) {
        if (IsError(item, CKErrorServerRecordChanged)) return YES;
    }
    return NO;
}

// The app uses one container. Keep Apple's requested delay across reconnects.
static NSTimeInterval RetryUntil;

double todos_cloud_retry_after(void) {
    @synchronized (TDCloudSession.class) {
        return MAX(0, RetryUntil - NSProcessInfo.processInfo.systemUptime);
    }
}

// Do not forward userInfo, which may contain records and account identifiers.
static NSString *Failure(NSString *action, NSError *error) {
    if (!error) return action;
    NSNumber *retry = error.userInfo[CKErrorRetryAfterKey];
    if (retry.doubleValue > 0) {
        @synchronized (TDCloudSession.class) {
            RetryUntil = MAX(RetryUntil, NSProcessInfo.processInfo.systemUptime + retry.doubleValue);
        }
    }
    return [NSString stringWithFormat:@"%@ (%@ %ld)", action, error.domain, (long)error.code];
}

typedef void (^Checked)(NSString *error);
typedef void (^HeadReply)(CKRecord *record, int64_t head, NSString *error);

@interface TDCloudSession ()
@property(nonatomic, strong) CKContainer *container;
@property(nonatomic, strong) CKDatabase *database;
@property(nonatomic, strong) CKRecordZoneID *zone;
@property(nonatomic) BOOL requireExistingZone;
// Only the signed Mac test helper installs this hook. It must persist
// ownership for the verified account before we can create the zone.
@property(nonatomic, copy) int32_t (^authorizeDelivery)(NSString *, int32_t);
@property(nonatomic, copy) NSString *account;
@property(atomic) BOOL invalidated;
@property(atomic) BOOL cancelled;
// Keep the server change tag observed with the final slot. A replacement
// between Rust's prefix check and the atomic save must invalidate the save.
@property(atomic, strong) CKRecord *observedHead;
// Retain the head from the start of prefix verification across page reads.
// The atomic save must use that exact server change tag.
@property(atomic, strong) CKRecord *compactionHead;
@property(nonatomic, strong) NSHashTable<CKDatabaseOperation *> *operations;
@property(atomic) NSTimeInterval checkSubscriptionAfter;
@end

@implementation TDCloudSession
- (instancetype)initWithContainer:(CKContainer *)container {
    if ((self = [super init])) {
        _operations = NSHashTable.weakObjectsHashTable;
        _container = container;
        _database = container.privateCloudDatabase;
        _zone = [[CKRecordZoneID alloc] initWithZoneName:todos_delivery_zone() ?: ZoneName
                                              ownerName:CKCurrentUserDefaultName];
        [[NSNotificationCenter defaultCenter] addObserver:self selector:@selector(accountChanged:)
            name:CKAccountChangedNotification object:nil];
    }
    return self;
}

- (void)cancel {
    NSArray *pending;
    @synchronized (self) {
        self.cancelled = YES;
        pending = self.operations.allObjects;
    }
    for (CKDatabaseOperation *op in pending) [op cancel];
}

- (BOOL)submit:(CKDatabaseOperation *)op {
    @synchronized (self) {
        if (self.cancelled || self.invalidated) return NO;
        [self.operations addObject:op];
    }
    [self.database addOperation:op];
    return YES;
}

- (void)accountChanged:(NSNotification *)note {
    self.invalidated = YES;
}

// Subscription failures never block a sync. A competing paired device can
// create the same subscription between the fetch and save. Check again later.
- (void)subscribe {
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    if (self.cancelled || self.invalidated || now < self.checkSubscriptionAfter || todos_cloud_retry_after() > 0) return;
    self.checkSubscriptionAfter = now + 300;
    NSString *subscription = SubscriptionID(self.zone.zoneName);
    [self.database fetchSubscriptionWithID:subscription completionHandler:^(CKSubscription *found, NSError *error) {
        if (self.cancelled || self.invalidated) return;
        if (error && !IsError(error, CKErrorUnknownItem)) {
            os_log_error(OS_LOG_DEFAULT, "Todos subscription lookup failed (%ld)", (long)error.code);
            Failure(@"Subscription lookup", error);
            return;
        }
        if (found) {
            if ([found isKindOfClass:CKRecordZoneSubscription.class] &&
                [((CKRecordZoneSubscription *)found).zoneID isEqual:self.zone] &&
                found.notificationInfo.shouldSendContentAvailable) {
                self.checkSubscriptionAfter = NSProcessInfo.processInfo.systemUptime + 21600;
                SubscriptionReady(self.zone);
                os_log(OS_LOG_DEFAULT, "Todos silent subscription verified");
            }
            return;
        }
        [self verify:^(NSString *problem) {
            if (problem) return;
            CKRecordZoneSubscription *sub = [[CKRecordZoneSubscription alloc]
                initWithZoneID:self.zone subscriptionID:subscription];
            CKNotificationInfo *info = [CKNotificationInfo new];
            info.shouldSendContentAvailable = YES;
            sub.notificationInfo = info;
            [self.database saveSubscription:sub completionHandler:^(CKSubscription *saved, NSError *failure) {
                if (failure || !saved) {
                    os_log_error(OS_LOG_DEFAULT, "Todos subscription save failed (%ld)", (long)failure.code);
                    Failure(@"Subscription save", failure);
                    return;
                }
                self.checkSubscriptionAfter = NSProcessInfo.processInfo.systemUptime + 21600;
                SubscriptionReady(self.zone);
                os_log(OS_LOG_DEFAULT, "Todos silent subscription saved");
            }];
        }];
    }];
}

- (CKRecordID *)slot:(int64_t)cursor {
    NSString *name = [NSString stringWithFormat:@"batch-%lld", cursor];
    return [[CKRecordID alloc] initWithRecordName:name zoneID:self.zone];
}

// Compare the actual user before and after each request. The notification
// also invalidates a session if the user switches away and back.
- (void)verify:(Checked)done {
    if (self.cancelled || self.invalidated) return done(@"iCloud account changed");
    [self.container fetchUserRecordIDWithCompletionHandler:^(CKRecordID *user, NSError *error) {
        if (error) return done(Failure(@"Could not check iCloud account", error));
        if (self.cancelled || self.invalidated || ![self.account isEqualToString:user.recordName]) {
            self.invalidated = YES;
            return done(@"iCloud account changed");
        }
        done(nil);
    }];
}

- (void)openZone:(TDOpenReply)reply {
    void (^ready)(CKRecordZone *, NSError *) = ^(CKRecordZone *zone, NSError *failure) {
        if (failure || ![zone.zoneID isEqual:self.zone])
            return reply(nil, Failure(@"Could not open private sync zone", failure));
        if (!(zone.capabilities & CKRecordZoneCapabilityAtomic))
            return reply(nil, @"The sync zone does not support atomic writes");
        [self verify:^(NSString *problem) { reply(self.account, problem); }];
    };
    [self.database fetchRecordZoneWithID:self.zone completionHandler:^(CKRecordZone *zone, NSError *failure) {
        BOOL missing = IsError(failure, CKErrorZoneNotFound);
        if (failure && !missing) return ready(zone, failure);
        if (self.cancelled || self.invalidated) return reply(nil, @"iCloud account changed");
        if ([self.zone.zoneName hasPrefix:@"TodosDelivery-"]) {
            if (self.authorizeDelivery) {
                if (!self.authorizeDelivery(self.account, missing))
                    return reply(nil, @"Could not confirm delivery enrollment. Check the UUID, iCloud account and local fixture.");
            } else if (missing) {
                return reply(nil, @"Missing delivery zone. Check the Mac enrollment, UUID and iCloud account.");
            }
        }
        if (!missing) return ready(zone, nil);
        if (self.requireExistingZone) return reply(nil, @"Missing test zone. Check the UUID and iCloud account.");
        if (self.cancelled || self.invalidated) return reply(nil, @"iCloud account changed");
        CKRecordZone *newZone = [[CKRecordZone alloc] initWithZoneID:self.zone];
        [self.database saveRecordZone:newZone completionHandler:ready];
    }];
}

- (void)open:(TDOpenReply)reply {
    [self.container fetchUserRecordIDWithCompletionHandler:^(CKRecordID *user, NSError *error) {
        if (error || !user.recordName.length)
            return reply(nil, Failure(@"Could not identify iCloud account", error));
        if (self.cancelled) return reply(nil, @"Sync cancelled");
        self.account = user.recordName;
        if (!self.invalidated) return [self openZone:reply];

        // First-time permission can trigger CKAccountChangedNotification during
        // the initial lookup. Before touching the zone, require a second lookup
        // of the same identity with no further notifications. Never reset an
        // established session or retry a write across an account change.
        self.invalidated = NO;
        [self verify:^(NSString *problem) {
            if (problem) return reply(nil, problem);
            [self openZone:reply];
        }];
    }];
}

- (void)readHead:(int64_t)cursor completion:(HeadReply)done {
    CKRecordID *key = [[CKRecordID alloc] initWithRecordName:@"head" zoneID:self.zone];
    [self verify:^(NSString *problem) {
        if (problem) return done(nil, 0, problem);
        [self.database fetchRecordWithID:key completionHandler:^(CKRecord *record, NSError *error) {
            if (self.cancelled || self.invalidated) return done(nil, 0, @"iCloud account changed");
            if (cursor == 0 && IsError(error, CKErrorUnknownItem)) {
                // Refuse to treat a lost head over existing batches as a new log.
                [self.database fetchRecordWithID:[self slot:0] completionHandler:^(CKRecord *first, NSError *missing) {
                    if (self.cancelled) return done(nil, 0, @"Sync cancelled");
                    if (first || !IsError(missing, CKErrorUnknownItem))
                        return done(nil, 0, Failure(@"Could not verify an empty sync zone", missing));
                    done([[CKRecord alloc] initWithRecordType:HeadType recordID:key], 0, nil);
                }];
                return;
            }
            if (error) return done(nil, 0, Failure(@"Could not read CloudKit head", error));
            NSNumber *next = record[@"nextCursor"];
            if (![record.recordType isEqualToString:HeadType] || ![record.recordID isEqual:key] ||
                ![next isKindOfClass:NSNumber.class] || CFGetTypeID((__bridge CFTypeRef)next) == CFBooleanGetTypeID() ||
                CFNumberIsFloatType((__bridge CFNumberRef)next) ||
                next.longLongValue <= 0 || next.longLongValue < cursor)
                return done(nil, 0, @"Invalid or truncated CloudKit history");
            done(record, next.longLongValue, nil);
        }];
    }];
}

- (void)fetch:(int64_t)cursor reply:(TDPageReply)completion {
    [self readHead:cursor completion:^(CKRecord *record, int64_t head, NSString *failure) {
        if (failure) return completion(0, nil, nil, failure);
        void (^reply)(int64_t, NSArray<NSData *> *, NSString *) = ^(int64_t next, NSArray<NSData *> *page, NSString *problem) {
            if (cursor == 0) self.compactionHead = problem ? nil : record;
            self.observedHead = !problem && cursor == next - 1 ? record : nil;
            completion(next, page, record.recordChangeTag, problem);
        };
        if (head == cursor) {
            [self verify:^(NSString *problem) { reply(head, @[], problem); }];
            return;
        }
        NSMutableArray<CKRecordID *> *ids = [NSMutableArray array];
        // A long history may already have retired slots 1...15. Probe
        // slot zero alone so bootstrap never requests deleted records.
        int64_t count = cursor == 0 && head >= 64 ? 1 : MIN(PageSize, head - cursor);
        for (int64_t i = 0; i < count; i++)
            [ids addObject:[self slot:cursor + i]];
        CKFetchRecordsOperation *op = [[CKFetchRecordsOperation alloc] initWithRecordIDs:ids];
        op.qualityOfService = NSQualityOfServiceUserInitiated;
        op.fetchRecordsCompletionBlock = ^(NSDictionary<CKRecordID *, CKRecord *> *records, NSError *error) {
            // Retired slots are absent. Only a scoped snapshot covering the
            // requested cursor can replace them. Rust checks its tag and range.
            if (IsError(error, CKErrorPartialFailure) || IsError(error, CKErrorUnknownItem) ||
                (!error && records.count != ids.count)) {
                if (self.cancelled || self.invalidated) return reply(0, nil, @"Sync interrupted");
                CKRecordID *key = [self slot:0];
                [self.database fetchRecordWithID:key completionHandler:^(CKRecord *root, NSError *failure) {
                    NSData *bytes = BatchData(root);
                    if (failure || ![root.recordID isEqual:key] || ![root.recordType isEqual:BatchType] ||
                        bytes.length < 8 || memcmp(bytes.bytes, "TDsnap01", 8) != 0)
                        return reply(0, nil, Failure(@"Missing CloudKit history", failure ?: error));
                    [self verify:^(NSString *problem) { reply(head, @[bytes], problem); }];
                }];
                return;
            }
            if (error) return reply(0, nil, Failure(@"Could not fetch encrypted batches", error));
            NSMutableArray<NSData *> *page = [NSMutableArray array];
            for (CKRecordID *key in ids) {
                CKRecord *batch = records[key];
                NSData *bytes = BatchData(batch);
                if (![batch.recordID isEqual:key] || ![batch.recordType isEqualToString:BatchType] ||
                    !bytes.length)
                    return reply(0, nil, @"Missing or invalid CloudKit batch");
                [page addObject:bytes];
            }
            [self verify:^(NSString *problem) { reply(head, page, problem); }];
        };
        if (![self submit:op]) reply(0, nil, @"Sync interrupted");
    }];
}

- (void)append:(int64_t)cursor bytes:(NSData *)bytes reply:(TDWriteReply)reply {
    HeadReply write = ^(CKRecord *record, int64_t head, NSString *failure) {
        if (failure) return reply(0, failure);
        if (head > cursor) return reply(0, nil); // Resolve by reading the occupied slot.
        // Mutate the fetched head so its server change tag preconditions the save.
        record[@"nextCursor"] = @(cursor + 1);
        CKRecord *batch = [[CKRecord alloc] initWithRecordType:BatchType recordID:[self slot:cursor]];
        [self save:bytes batch:batch head:record deleting:nil reply:reply];
    };
    CKRecord *observed = self.observedHead;
    self.observedHead = nil;
    if (observed && [observed[@"nextCursor"] longLongValue] == cursor)
        return write(observed, cursor, nil);
    [self readHead:cursor completion:write];
}

// Compare the authenticated original bytes before relying on the fetched
// record's server change tag. Both records and all deletes commit together.
- (void)compact:(NSData *)original snapshot:(NSData *)snapshot first:(int64_t)first
           end:(int64_t)end head:(int64_t)expected reply:(TDWriteReply)reply {
    if (first < 1 || first >= end || end > expected || end - first > 128)
        return reply(0, @"Invalid compaction range");
    CKRecord *record = self.compactionHead;
    self.compactionHead = nil;
    if (!record || [record[@"nextCursor"] longLongValue] != expected) return reply(0, nil);
    [self verify:^(NSString *failure) {
        if (failure) return reply(0, failure);
        CKRecordID *key = [self slot:0];
        [self.database fetchRecordWithID:key completionHandler:^(CKRecord *batch, NSError *error) {
            if (error) return reply(0, Failure(@"Could not check sync snapshot", error));
            if (![batch.recordID isEqual:key] || ![batch.recordType isEqual:BatchType] ||
                ![BatchData(batch) isEqualToData:original]) return reply(0, nil);
            NSMutableArray *deletions = [NSMutableArray array];
            for (int64_t i = first; i < end; i++) [deletions addObject:[self slot:i]];
            record[@"nextCursor"] = @(expected);
            batch[@"ciphertext"] = nil;
            batch[@"ciphertextAsset"] = nil;
            [self save:snapshot batch:batch head:record deleting:deletions reply:reply];
        }];
    }];
}

- (void)save:(NSData *)bytes batch:(CKRecord *)batch head:(CKRecord *)record
    deleting:(NSArray<CKRecordID *> *)deletions reply:(TDWriteReply)reply {
    NSURL *staged = nil;
    if (bytes.length > InlineLimit) {
        staged = [NSFileManager.defaultManager.temporaryDirectory
            URLByAppendingPathComponent:NSUUID.UUID.UUIDString];
        NSError *error = nil;
        if (![bytes writeToURL:staged options:NSDataWritingAtomic error:&error])
            return reply(0, Failure(@"Could not stage encrypted CloudKit asset", error));
        batch[@"ciphertextAsset"] = [[CKAsset alloc] initWithFileURL:staged];
    } else {
        batch[@"ciphertext"] = bytes;
    }
    CKModifyRecordsOperation *op = [[CKModifyRecordsOperation alloc]
        initWithRecordsToSave:@[record, batch] recordIDsToDelete:deletions];
    op.atomic = YES;
    op.qualityOfService = NSQualityOfServiceUserInitiated;
    op.savePolicy = CKRecordSaveIfServerRecordUnchanged;
    op.modifyRecordsCompletionBlock = ^(NSArray<CKRecord *> *saved, NSArray *deleted, NSError *error) {
        RemoveStagingFile(staged);
        if (error && !IsConflict(error))
            return reply(0, Failure(@"Could not save encrypted history", error));
        if (!error && (saved.count != 2 || deleted.count != deletions.count)) return reply(0, @"Incomplete CloudKit write");
        [self verify:^(NSString *problem) { reply(error == nil, problem); }];
    };
    [self verify:^(NSString *problem) {
        if (problem) {
            RemoveStagingFile(staged);
            return reply(0, problem);
        }
        if (![self submit:op]) {
            RemoveStagingFile(staged);
            reply(0, @"Sync interrupted");
        }
    }];
}
@end

TDCloudSession *todos_cloud_create(NSString *identifier) {
    @autoreleasepool {
        @try {
            CKContainer *container = [CKContainer containerWithIdentifier:identifier];
            return [[TDCloudSession alloc] initWithContainer:container];
        } @catch (NSException *exception) {
            // A misconfigured container must not unwind through Rust.
            return nil;
        }
    }
}

void todos_cloud_cancel(TDCloudSession *session) {
    @autoreleasepool { [session cancel]; }
}

void todos_cloud_open(TDCloudSession *session, TDOpenReply reply) {
    @autoreleasepool { [session open:reply]; }
}

NSString *todos_cloud_session_zone(TDCloudSession *session) {
    return session.zone.zoneName;
}

void todos_cloud_subscribe(TDCloudSession *session) {
    @autoreleasepool { [session subscribe]; }
}

// Push payloads are wake-ups only. Authentication, ordering and the actual
// contents always come from the normal encrypted history.
static atomic_uchar PushPending;

bool todos_cloud_push(NSDictionary *info) {
    CKNotification *note = [CKNotification notificationFromRemoteNotificationDictionary:info];
    NSString *zone = todos_delivery_zone() ?: ZoneName;
    // CloudKit may prune the container or zone from a coalesced notification.
    // Always require our subscription and reject mismatches when provided.
    if (![note isKindOfClass:CKRecordZoneNotification.class] ||
        ![note.subscriptionID isEqual:SubscriptionID(zone)] ||
        (note.containerIdentifier && ![note.containerIdentifier isEqual:
            [NSBundle.mainBundle objectForInfoDictionaryKey:@"TodosCloudKitContainer"]]))
        return false;
    CKRecordZoneNotification *change = (CKRecordZoneNotification *)note;
    if (change.databaseScope != CKDatabaseScopePrivate ||
        (change.recordZoneID && ![change.recordZoneID.zoneName isEqual:zone])) return false;
    os_log(OS_LOG_DEFAULT, "Todos received a private zone notification");
    uint8_t signal = 1;
    if (todos_delivery_zone()) {
        if ([NSProcessInfo.processInfo.environment[@"TODOS_DROP_PUSH"] isEqual:@"1"]) {
            fprintf(stderr, "DELIVERY_DROPPED zone=%s\n", zone.UTF8String);
            return false;
        }
#if TARGET_OS_OSX
        // Received runs on the main thread. The sync worker must not call AppKit.
        if (NSApp && !NSApp.active) signal = 2;
        fprintf(stderr, "DELIVERY_RECEIVED zone=%s unfocused=%s\n", zone.UTF8String,
                signal == 2 ? "true" : "false");
#endif
    }
    atomic_store(&PushPending, signal);
    return true;
}

uint8_t todos_cloud_take_push(void) {
    return atomic_exchange(&PushPending, 0);
}

#if TARGET_OS_OSX
static void Received(id __unused delegate, SEL __unused selector, NSApplication *__unused app, NSDictionary *info) {
    if (!todos_cloud_push(info)) os_log(OS_LOG_DEFAULT, "Todos ignored an unrelated push");
}

static void Registered(id __unused delegate, SEL __unused selector, NSApplication *__unused app, NSData *__unused token) {
    os_log(OS_LOG_DEFAULT, "Todos registered for silent pushes");
    if (todos_delivery_zone()) fprintf(stderr, "DELIVERY_REGISTERED zone=%s\n", todos_delivery_zone().UTF8String);
}

static void RegistrationFailed(id __unused delegate, SEL __unused selector, NSApplication *__unused app, NSError *error) {
    os_log_error(OS_LOG_DEFAULT, "Todos push registration failed (%ld)", (long)error.code);
}

// GPUI owns the NSApplication delegate. Add only its missing optional
// callbacks, without replacing the delegate or overriding any handlers.
void todos_cloud_register_mac(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        Class cls = [NSApp.delegate class];
        if (!cls || ![NSStringFromClass(cls) isEqual:@"GPUIApplicationDelegate"]) return;
        class_addMethod(cls, @selector(application:didReceiveRemoteNotification:), (IMP)Received, "v@:@@");
        class_addMethod(cls, @selector(application:didRegisterForRemoteNotificationsWithDeviceToken:),
                        (IMP)Registered, "v@:@@");
        class_addMethod(cls, @selector(application:didFailToRegisterForRemoteNotificationsWithError:),
                        (IMP)RegistrationFailed, "v@:@@");
        [NSApp registerForRemoteNotifications];
    });
}
#endif

void todos_cloud_fetch(TDCloudSession *session, int64_t cursor, TDPageReply reply) {
    @autoreleasepool { [session fetch:cursor reply:reply]; }
}

void todos_cloud_compact(TDCloudSession *session, NSData *original, NSData *snapshot,
                         int64_t first, int64_t end, int64_t head, TDWriteReply reply) {
    @autoreleasepool { [session compact:original snapshot:snapshot first:first end:end head:head reply:reply]; }
}

void todos_cloud_append(TDCloudSession *session, int64_t cursor, NSData *bytes, TDWriteReply reply) {
    @autoreleasepool { [session append:cursor bytes:bytes reply:reply]; }
}
