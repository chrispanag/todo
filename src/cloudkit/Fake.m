// Test-only stand-in for the container and private database. All record IDs,
// values, operations and callbacks go through the production CloudKit code.
#import "CloudKit.h"

static NSError *Error(CKErrorCode code) {
    return [NSError errorWithDomain:CKErrorDomain code:code userInfo:nil];
}

@interface TDCloudSession (FakeNotifications)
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
        if ([self.fault isEqual:@"no-head"]) record = nil;
        if ([self.fault isEqual:@"bad-head"]) record[@"nextCursor"] = @(-1);
    }
    reply(record, record ? nil : Error(CKErrorUnknownItem));
}

- (void)addOperation:(CKDatabaseOperation *)operation {
    // Defer completion to exercise the lifetime of the Rust sender and data.
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
        if ([operation isKindOfClass:CKFetchRecordsOperation.class]) {
            CKFetchRecordsOperation *fetch = (id)operation;
            NSMutableDictionary *results = [NSMutableDictionary dictionary];
            for (CKRecordID *key in fetch.recordIDs.reverseObjectEnumerator) {
                if (![self.fault isEqual:@"gap"]) results[key] = self.records[key];
            }
            if ([self.fault isEqual:@"switch-during-read"]) self.fault = @"switch";
            fetch.fetchRecordsCompletionBlock(results, nil);
            return;
        }
        CKModifyRecordsOperation *save = (id)operation;
        CKRecord *head = save.recordsToSave.firstObject;
        CKRecord *batch = save.recordsToSave.lastObject;
        if (!save.atomic || save.savePolicy != CKRecordSaveIfServerRecordUnchanged ||
            save.recordsToSave.count != 2 || save.recordIDsToDelete.count ||
            ![head.recordID.zoneID isEqual:self.zoneID] || ![batch.recordID.zoneID isEqual:self.zoneID] ||
            ![self.zoneID.zoneName isEqual:@"TodosSyncV1"] || ![head.recordType isEqual:@"TodosHead"] ||
            ![head.recordID.recordName isEqual:@"head"] || ![batch.recordType isEqual:@"TodosBatch"] ||
            (![batch.allKeys isEqual:@[@"ciphertext"]] && ![batch.allKeys isEqual:@[@"ciphertextAsset"]]) ||
            ![head.allKeys isEqual:@[@"nextCursor"]] ||
            self.records[batch.recordID]) {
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
        save.modifyRecordsCompletionBlock(save.recordsToSave, nil, nil);
    });
}
@end

TDFakeCloud *todos_cloud_fake_new(void) NS_RETURNS_RETAINED {
    TDFakeCloud *cloud = [TDFakeCloud new];
    cloud.records = [NSMutableDictionary dictionary];
    cloud.assets = [NSMutableArray array];
    return cloud;
}

TDCloudSession *todos_cloud_fake_session(TDFakeCloud *cloud) NS_RETURNS_RETAINED {
    TDCloudSession *session = [[TDCloudSession alloc] initWithContainer:(id)cloud];
    cloud.openingSession = session;
    return session;
}

void todos_cloud_fake_fault(TDFakeCloud *cloud, NSString *fault) {
    cloud.fault = fault;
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
