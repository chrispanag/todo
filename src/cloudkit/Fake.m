// Test-only stand-in for the container and private database. All record IDs,
// values, operations and callbacks go through the production CloudKit code.
#import "CloudKit.h"

static NSError *Error(CKErrorCode code) {
    return [NSError errorWithDomain:CKErrorDomain code:code userInfo:nil];
}

@interface TDCloudSession (FakeNotifications)
@property(nonatomic, strong) CKRecordZoneID *zone;
- (void)accountChanged:(NSNotification *)note;
@end

@interface TDFakeCloud : NSObject
@property(nonatomic, weak) TDCloudSession *openingSession;
@property(nonatomic, strong) NSMutableDictionary<CKRecordID *, CKRecord *> *records;
@property(nonatomic, strong) CKRecordZoneID *zoneID;
@property(nonatomic, copy) NSString *fault;
@property(nonatomic, strong) NSMutableArray<NSURL *> *assets;
@property(nonatomic, strong) NSURL *lastUpload;
@property(nonatomic, strong) CKRecordZoneSubscription *subscription;
@property(nonatomic) NSUInteger saves;
@property(nonatomic, strong) TDFakeCloud *replacement;
@property(nonatomic, strong) NSMapTable<CKRecord *, CKRecord *> *observedHeads;
@property(nonatomic, strong) CKModifyRecordsOperation *stalled;
@end

@implementation TDFakeCloud
- (void)dealloc {
    for (NSURL *url in _assets) [NSFileManager.defaultManager removeItemAtURL:url error:NULL];
}

- (CKDatabase *)privateCloudDatabase { return (id)self; }

- (void)fetchSubscriptionWithID:(NSString *)identifier completionHandler:(void (^)(CKSubscription *, NSError *))reply {
    if ([self.fault isEqual:@"subscription-offline"]) return reply(nil, Error(CKErrorNetworkUnavailable));
    if (![self.subscription.subscriptionID isEqual:identifier]) return reply(nil, Error(CKErrorUnknownItem));
    reply(self.subscription, nil);
}

- (void)saveSubscription:(CKRecordZoneSubscription *)sub completionHandler:(void (^)(CKSubscription *, NSError *))reply {
    self.saves++;
    self.subscription = sub;
    reply(sub, nil);
}

- (void)fetchUserRecordIDWithCompletionHandler:(void (^)(CKRecordID *, NSError *))reply {
    NSString *user = [self.fault isEqual:@"switch"] ? @"other" : @"account";
    if ([self.fault hasPrefix:@"initial-notification"]) {
        // Target this session only. Posting globally would invalidate other tests.
        [self.openingSession accountChanged:[NSNotification notificationWithName:CKAccountChangedNotification object:nil]];
        if ([self.fault isEqual:@"initial-notification-switch"]) self.fault = @"switch";
        else if ([self.fault isEqual:@"initial-notification"]) self.fault = @"";
    }
    reply([[CKRecordID alloc] initWithRecordName:user], nil);
}

- (CKRecordZoneCapabilities)capabilities {
    return [self.fault isEqual:@"non-atomic"] ? 0 : CKRecordZoneCapabilityAtomic;
}

- (void)fetchRecordZoneWithID:(CKRecordZoneID *)zoneID completionHandler:(void (^)(CKRecordZone *, NSError *))reply {
    if (!self.zoneID) return reply(nil, Error(CKErrorZoneNotFound));
    reply((id)self, nil);
}

- (void)saveRecordZone:(CKRecordZone *)zone completionHandler:(void (^)(CKRecordZone *, NSError *))reply {
    self.zoneID = zone.zoneID;
    reply((id)self, nil);
}

- (void)fetchRecordWithID:(CKRecordID *)key completionHandler:(void (^)(CKRecord *, NSError *))reply {
    CKRecord *record = [self.records[key] copy];
    if ([key.recordName isEqual:@"head"]) {
        if (record) [self.observedHeads setObject:self.records[key] forKey:record];
        if ([self.fault isEqual:@"offline"]) return reply(nil, Error(CKErrorNetworkUnavailable));
        if ([self.fault isEqual:@"no-head"]) record = nil;
        if ([self.fault isEqual:@"bad-head"]) record[@"nextCursor"] = @(-1);
    }
    reply(record, record ? nil : Error(CKErrorUnknownItem));
}

- (void)addOperation:(CKDatabaseOperation *)operation {
    if ([self.fault isEqual:@"stall-save"]) {
        self.stalled = (id)operation;
        return;
    }
    // Defer completion to exercise the lifetime of the Rust sender and data.
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        if ([operation isKindOfClass:CKFetchRecordsOperation.class]) {
            CKFetchRecordsOperation *fetch = (id)operation;
            NSMutableDictionary *results = [NSMutableDictionary dictionary];
            NSMutableDictionary *errors = [NSMutableDictionary dictionary];
            for (CKRecordID *key in fetch.recordIDs.reverseObjectEnumerator) {
                if (![self.fault isEqual:@"gap"]) results[key] = self.records[key];
                if (results[key]) continue;
                errors[key] = Error(CKErrorUnknownItem);
                if ([key.recordName isEqual:@"batch-1"]) {
                    if ([self.fault isEqual:@"missing-error"]) errors[key] = nil;
                    if ([self.fault isEqual:@"wrong-error"]) errors[key] = Error(CKErrorNetworkUnavailable);
                    if ([self.fault isEqual:@"wrong-domain"])
                        errors[key] = [NSError errorWithDomain:NSCocoaErrorDomain code:CKErrorUnknownItem userInfo:nil];
                }
            }
            if ([self.fault isEqual:@"switch-during-read"]) self.fault = @"switch";
            if (self.replacement && [fetch.recordIDs.lastObject.recordName isEqual:@"batch-63"]) {
                self.records = [self.replacement.records mutableCopy];
                self.replacement = nil;
            }
            fetch.fetchRecordsCompletionBlock(results, results.count == fetch.recordIDs.count ? nil :
                [NSError errorWithDomain:CKErrorDomain code:CKErrorPartialFailure
                                userInfo:@{ CKPartialErrorsByItemIDKey: errors }]);
            return;
        }
        CKModifyRecordsOperation *save = (id)operation;
        CKRecord *head = save.recordsToSave.firstObject;
        CKRecord *batch = save.recordsToSave.lastObject;
        // Object identity models the version from which this head was read.
        if ([self.observedHeads objectForKey:head] != self.records[head.recordID]) {
            save.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorServerRecordChanged));
            return;
        }
        BOOL compact = save.recordIDsToDelete.count > 0;
        if (compact) {
            if (![batch.recordID.recordName isEqual:@"batch-0"] ||
                ![head[@"nextCursor"] isEqual:self.records[head.recordID][@"nextCursor"]] ||
                [self.fault isEqual:@"compact-race"]) {
                save.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorServerRecordChanged));
                return;
            }
            for (CKRecordID *key in save.recordIDsToDelete) {
                if (!self.records[key] || [key isEqual:batch.recordID] || [key isEqual:head.recordID]) {
                    save.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorUnknownItem));
                    return;
                }
            }
        }
        if (!save.atomic || save.savePolicy != CKRecordSaveIfServerRecordUnchanged ||
            save.recordsToSave.count != 2 ||
            ![head.recordID.zoneID isEqual:self.zoneID] || ![batch.recordID.zoneID isEqual:self.zoneID] ||
            ![self.zoneID.zoneName isEqual:@"TodosSyncV1"] || ![head.recordType isEqual:@"TodosHead"] ||
            ![head.recordID.recordName isEqual:@"head"] || ![batch.recordType isEqual:@"TodosBatch"] ||
            (![batch.allKeys isEqual:@[@"ciphertext"]] && ![batch.allKeys isEqual:@[@"ciphertextAsset"]]) ||
            ![head.allKeys isEqual:@[@"nextCursor"]] ||
            (!compact && self.records[batch.recordID])) {
            save.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorInvalidArguments));
            return;
        }
        CKAsset *asset = batch[@"ciphertextAsset"];
        self.lastUpload = asset.fileURL;
        if ([self.fault isEqual:@"quota"]) {
            save.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorQuotaExceeded));
            return;
        }
        if (asset) {
            NSURL *url = [NSFileManager.defaultManager.temporaryDirectory
                URLByAppendingPathComponent:NSUUID.UUID.UUIDString];
            if (![NSFileManager.defaultManager copyItemAtURL:asset.fileURL toURL:url error:NULL])
                return save.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorAssetFileNotFound));
            [self.assets addObject:url];
            batch[@"ciphertextAsset"] = [[CKAsset alloc] initWithFileURL:url];
        }
        // Simulate an incomplete retirement despite a successful response.
        for (CKRecordID *key in save.recordIDsToDelete) {
            if ([self.fault isEqual:@"partial-delete"] && [key isEqual:save.recordIDsToDelete.firstObject]) continue;
            [self.records removeObjectForKey:key];
        }
        self.records[head.recordID] = head;
        if ([self.fault isEqual:@"race"]) {
            batch[@"ciphertext"] = [@"winner" dataUsingEncoding:NSUTF8StringEncoding];
            self.records[batch.recordID] = batch;
            NSDictionary *items = @{head.recordID: Error(CKErrorServerRecordChanged),
                                    batch.recordID: Error(CKErrorBatchRequestFailed)};
            NSError *error = [NSError errorWithDomain:CKErrorDomain code:CKErrorPartialFailure
                userInfo:@{CKPartialErrorsByItemIDKey:items}];
            save.modifyRecordsCompletionBlock(nil, nil, error);
            return;
        }
        self.records[batch.recordID] = batch;
        if ([self.fault isEqual:@"lost-reply"]) {
            save.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorNetworkFailure));
            return;
        }
        save.modifyRecordsCompletionBlock(save.recordsToSave, save.recordIDsToDelete, nil);
    });
}
@end

TDFakeCloud *todos_cloud_fake_new(void) NS_RETURNS_RETAINED {
    TDFakeCloud *cloud = [TDFakeCloud new];
    cloud.observedHeads = [NSMapTable mapTableWithKeyOptions:NSPointerFunctionsWeakMemory | NSPointerFunctionsObjectPointerPersonality
                                              valueOptions:NSPointerFunctionsWeakMemory];
    cloud.records = [NSMutableDictionary dictionary];
    cloud.assets = [NSMutableArray array];
    return cloud;
}

TDCloudSession *todos_cloud_fake_session(TDFakeCloud *cloud) NS_RETURNS_RETAINED {
    TDCloudSession *session = [[TDCloudSession alloc] initWithContainer:(id)cloud];
    cloud.openingSession = session;
    return session;
}

void todos_cloud_fake_set_zone(TDCloudSession *session, NSString *name) {
    session.zone = [[CKRecordZoneID alloc] initWithZoneName:name ownerName:CKCurrentUserDefaultName];
}

void todos_cloud_fake_swap_after_read(TDFakeCloud *cloud, TDFakeCloud *replacement) {
    cloud.replacement = replacement;
}

void todos_cloud_fake_fault(TDFakeCloud *cloud, NSString *fault) {
    cloud.fault = fault;
}

bool todos_cloud_fake_finish_cancelled(TDFakeCloud *cloud) {
    CKModifyRecordsOperation *op = cloud.stalled;
    cloud.stalled = nil;
    if (!op) return false;
    op.modifyRecordsCompletionBlock(nil, nil, Error(CKErrorOperationCancelled));
    return op.cancelled;
}

bool todos_cloud_fake_upload_removed(TDFakeCloud *cloud) {
    return cloud.lastUpload && ![NSFileManager.defaultManager fileExistsAtPath:cloud.lastUpload.path];
}

bool todos_cloud_fake_subscribed(TDFakeCloud *cloud) {
    CKNotificationInfo *info = cloud.subscription.notificationInfo;
    return cloud.saves == 1 && [cloud.subscription.zoneID isEqual:cloud.zoneID] &&
        [cloud.subscription.subscriptionID isEqual:@"TodosSyncV1.changes"] &&
        info.shouldSendContentAvailable && !info.alertBody && !info.soundName && !info.shouldBadge;
}
