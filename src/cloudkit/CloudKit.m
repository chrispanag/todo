#import "CloudKit.h"
#import <os/log.h>
#import <stdatomic.h>
#if TARGET_OS_OSX
#import <AppKit/AppKit.h>
#import <objc/runtime.h>
#endif

static NSString *const SubscriptionID = @"TodosSyncV1.changes";
// The private zone contains a single mutable head and immutable ciphertext
// records. No query indexes or CloudKit change tokens are needed.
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
@property(nonatomic, copy) NSString *account;
@property(atomic) BOOL invalidated;
@property(atomic) NSTimeInterval checkSubscriptionAfter;
@end

@implementation TDCloudSession
- (instancetype)initWithContainer:(CKContainer *)container {
    if ((self = [super init])) {
        _container = container;
        _database = container.privateCloudDatabase;
        _zone = [[CKRecordZoneID alloc] initWithZoneName:ZoneName ownerName:CKCurrentUserDefaultName];
        [[NSNotificationCenter defaultCenter] addObserver:self selector:@selector(accountChanged:)
            name:CKAccountChangedNotification object:nil];
    }
    return self;
}

- (void)accountChanged:(NSNotification *)note {
    self.invalidated = YES;
}

// Subscription failures never block a sync. A competing paired device can
// create the same subscription between the fetch and save. Check again later.
- (void)subscribe {
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    if (self.invalidated || now < self.checkSubscriptionAfter || todos_cloud_retry_after() > 0) return;
    self.checkSubscriptionAfter = now + 300;
    [self.database fetchSubscriptionWithID:SubscriptionID completionHandler:^(CKSubscription *found, NSError *error) {
        if (self.invalidated) return;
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
                os_log(OS_LOG_DEFAULT, "Todos silent subscription verified");
            }
            return;
        }
        [self verify:^(NSString *problem) {
            if (problem) return;
            CKRecordZoneSubscription *sub = [[CKRecordZoneSubscription alloc]
                initWithZoneID:self.zone subscriptionID:SubscriptionID];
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
    if (self.invalidated) return done(@"iCloud account changed");
    [self.container fetchUserRecordIDWithCompletionHandler:^(CKRecordID *user, NSError *error) {
        if (error) return done(Failure(@"Could not check iCloud account", error));
        if (self.invalidated || ![self.account isEqualToString:user.recordName]) {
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
        if (!IsError(failure, CKErrorZoneNotFound)) return ready(zone, failure);
        if (self.invalidated) return reply(nil, @"iCloud account changed");
        CKRecordZone *newZone = [[CKRecordZone alloc] initWithZoneID:self.zone];
        [self.database saveRecordZone:newZone completionHandler:ready];
    }];
}

- (void)open:(TDOpenReply)reply {
    [self.container fetchUserRecordIDWithCompletionHandler:^(CKRecordID *user, NSError *error) {
        if (error || !user.recordName.length)
            return reply(nil, Failure(@"Could not identify iCloud account", error));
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
            if (self.invalidated) return done(nil, 0, @"iCloud account changed");
            if (cursor == 0 && IsError(error, CKErrorUnknownItem)) {
                // Refuse to treat a lost head over existing batches as a new log.
                [self.database fetchRecordWithID:[self slot:0] completionHandler:^(CKRecord *first, NSError *missing) {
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

- (void)fetch:(int64_t)cursor reply:(TDPageReply)reply {
    [self readHead:cursor completion:^(CKRecord * __unused record, int64_t head, NSString *failure) {
        if (failure) return reply(0, nil, failure);
        if (head == cursor) {
            [self verify:^(NSString *problem) { reply(head, @[], problem); }];
            return;
        }
        NSMutableArray<CKRecordID *> *ids = [NSMutableArray array];
        for (int64_t i = 0; i < MIN(PageSize, head - cursor); i++)
            [ids addObject:[self slot:cursor + i]];
        CKFetchRecordsOperation *op = [[CKFetchRecordsOperation alloc] initWithRecordIDs:ids];
        op.qualityOfService = NSQualityOfServiceUserInitiated;
        op.fetchRecordsCompletionBlock = ^(NSDictionary<CKRecordID *, CKRecord *> *records, NSError *error) {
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
        [self.database addOperation:op];
    }];
}

- (void)append:(int64_t)cursor bytes:(NSData *)bytes reply:(TDWriteReply)reply {
    [self readHead:cursor completion:^(CKRecord *record, int64_t head, NSString *failure) {
        if (failure) return reply(0, failure);
        if (head > cursor) return reply(0, nil); // Resolve by reading the occupied slot.
        // Mutate the fetched head so its server change tag preconditions the save.
        record[@"nextCursor"] = @(cursor + 1);
        CKRecord *batch = [[CKRecord alloc] initWithRecordType:BatchType recordID:[self slot:cursor]];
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
            initWithRecordsToSave:@[record, batch] recordIDsToDelete:nil];
        op.atomic = YES;
        op.qualityOfService = NSQualityOfServiceUserInitiated;
        op.savePolicy = CKRecordSaveIfServerRecordUnchanged;
        op.modifyRecordsCompletionBlock = ^(NSArray<CKRecord *> *saved, NSArray * __unused deleted, NSError *error) {
            RemoveStagingFile(staged);
            if (error && !IsConflict(error))
                return reply(0, Failure(@"Could not append encrypted batch", error));
            if (!error && saved.count != 2) return reply(0, @"Incomplete CloudKit write");
            [self verify:^(NSString *problem) { reply(error == nil, problem); }];
        };
        [self verify:^(NSString *problem) {
            if (problem) {
                RemoveStagingFile(staged);
                return reply(0, problem);
            }
            [self.database addOperation:op];
        }];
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

void todos_cloud_open(TDCloudSession *session, TDOpenReply reply) {
    @autoreleasepool { [session open:reply]; }
}

void todos_cloud_subscribe(TDCloudSession *session) {
    @autoreleasepool { [session subscribe]; }
}

// Push payloads are wake-ups only. Authentication, ordering and the actual
// contents always come from the normal encrypted history.
static atomic_bool PushPending;

bool todos_cloud_push(NSDictionary *info) {
    CKNotification *note = [CKNotification notificationFromRemoteNotificationDictionary:info];
    // CloudKit may prune the container or zone from a coalesced notification.
    // Always require our subscription and reject mismatches when provided.
    if (![note isKindOfClass:CKRecordZoneNotification.class] ||
        ![note.subscriptionID isEqual:SubscriptionID] ||
        (note.containerIdentifier && ![note.containerIdentifier isEqual:
            [NSBundle.mainBundle objectForInfoDictionaryKey:@"TodosCloudKitContainer"]]))
        return false;
    CKRecordZoneNotification *change = (CKRecordZoneNotification *)note;
    if (change.databaseScope != CKDatabaseScopePrivate ||
        (change.recordZoneID && ![change.recordZoneID.zoneName isEqual:ZoneName])) return false;
    os_log(OS_LOG_DEFAULT, "Todos received a private zone notification");
    atomic_store(&PushPending, true);
    return true;
}

bool todos_cloud_take_push(void) {
    return atomic_exchange(&PushPending, false);
}

#if TARGET_OS_OSX
static void Received(id __unused delegate, SEL __unused selector, NSApplication *__unused app, NSDictionary *info) {
    if (!todos_cloud_push(info)) os_log(OS_LOG_DEFAULT, "Todos ignored an unrelated push");
}

static void Registered(id __unused delegate, SEL __unused selector, NSApplication *__unused app, NSData *__unused token) {
    os_log(OS_LOG_DEFAULT, "Todos registered for silent pushes");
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

void todos_cloud_append(TDCloudSession *session, int64_t cursor, NSData *bytes, TDWriteReply reply) {
    @autoreleasepool { [session append:cursor bytes:bytes reply:reply]; }
}
