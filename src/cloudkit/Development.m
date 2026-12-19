// Test archive only. Never pass an arbitrary zone name to a destructive operation.
#import "CloudKit.h"
#if TARGET_OS_OSX
#import <Security/SecTask.h>

@interface TDCloudSession (Development)
@property(nonatomic, strong) CKRecordZoneID *zone;
@property(nonatomic) BOOL requireExistingZone;
@property(nonatomic, copy) int32_t (^authorizeDelivery)(NSString *, int32_t);
@property(nonatomic, readonly) CKDatabase *database;
- (void)verify:(void (^)(NSString *))reply;
- (CKRecordID *)slot:(int64_t)cursor;
@end

static CKRecordZoneID *DevelopmentZone(NSString *run, BOOL delivery) {
    NSUUID *uuid = [[NSUUID alloc] initWithUUIDString:run];
    if (!uuid) return nil;
    SecTaskRef task = SecTaskCreateFromSelf(NULL);
    if (!task) return nil;
    id environment = CFBridgingRelease(SecTaskCopyValueForEntitlement(task,
        CFSTR("com.apple.developer.icloud-container-environment"), NULL));
    CFRelease(task);
    if (![environment isEqual:@"Development"] ||
        ![[NSBundle.mainBundle objectForInfoDictionaryKey:@"TodosCloudKitEnvironment"] isEqual:@"Development"])
        return nil;
    NSString *name = delivery
        ? [@"TodosDelivery-" stringByAppendingString:uuid.UUIDString]
        : [@"TodosDevelopment-" stringByAppendingString:uuid.UUIDString.lowercaseString];
    return [[CKRecordZoneID alloc] initWithZoneName:name ownerName:CKCurrentUserDefaultName];
}

TDCloudSession *todos_development_create(NSString *identifier, NSString *run, bool delivery) NS_RETURNS_RETAINED {
    @autoreleasepool {
        CKRecordZoneID *zone = DevelopmentZone(run, delivery);
        if (delivery && ![zone.zoneName isEqual:todos_delivery_zone()]) return nil;
        if (!zone || ![identifier isEqual:[NSBundle.mainBundle objectForInfoDictionaryKey:@"TodosCloudKitContainer"]])
            return nil;
        TDCloudSession *session = todos_cloud_create(identifier);
        session.zone = zone;
        return session;
    }
}

// Apply at the point where open would create a zone. A preflight lookup
// alone would still allow creation if the account changed between requests.
void todos_development_require_existing(TDCloudSession *session) {
    session.requireExistingZone = YES;
}

void todos_development_enroll(TDCloudSession *session, int32_t (^authorize)(NSString *, int32_t)) {
    session.authorizeDelivery = authorize;
}

void todos_development_delete(TDCloudSession *session, NSString *run, TDWriteReply reply) {
    @autoreleasepool {
        CKRecordZoneID *zone = DevelopmentZone(run, [session.zone.zoneName hasPrefix:@"TodosDelivery-"]);
        if (![zone isEqual:session.zone]) return reply(0, @"Refusing to delete a non-test zone");
        [session verify:^(NSString *problem) {
            if (problem) return reply(0, problem);
            [session.database deleteRecordZoneWithID:zone completionHandler:^(CKRecordZoneID *deleted, NSError *error) {
                if (error || ![deleted isEqual:zone]) return reply(0, @"Could not remove disposable CloudKit zone");
                reply(1, nil);
            }];
        }];
    }
}

// Inspect the server record independently of the production reader's fallback
// to inline bytes. A large payload alone does not establish that it used CKAsset.
void todos_development_check_asset(TDCloudSession *session, TDWriteReply reply) {
    @autoreleasepool {
        CKRecordID *key = [session slot:0];
        [session.database fetchRecordWithID:key completionHandler:^(CKRecord *record, NSError *error) {
            CKAsset *asset = record[@"ciphertextAsset"];
            if (error || ![record.recordID isEqual:key] || record[@"ciphertext"] ||
                ![asset isKindOfClass:CKAsset.class] || !asset.fileURL.isFileURL ||
                [NSData dataWithContentsOfURL:asset.fileURL].length <= 512 * 1024)
                return reply(0, @"Expected a snapshot CKAsset over 512 KiB");
            reply(1, nil);
        }];
    }
}

@interface TDCloudSession (DevelopmentDeletionCheck)
- (BOOL)submit:(CKDatabaseOperation *)op;
@end

// The normal reader can return the snapshot for a whole partially missing
// page. Fetch raw IDs instead. Include the root as a positive control so the
// result must be a partial failure with one item error per retired slot.
void todos_development_check_deleted(TDCloudSession *session, int64_t first, int64_t end, TDWriteReply reply) {
    @autoreleasepool {
        if (first < 1 || end <= first || end - first > 128) return reply(0, @"Invalid retirement range");
        CKRecordID *root = [session slot:0];
        NSMutableArray *ids = [NSMutableArray arrayWithObject:root];
        for (int64_t slot = first; slot < end; slot++) [ids addObject:[session slot:slot]];
        CKFetchRecordsOperation *op = [[CKFetchRecordsOperation alloc] initWithRecordIDs:ids];
        op.desiredKeys = @[];
        op.qualityOfService = NSQualityOfServiceUserInitiated;
        op.fetchRecordsCompletionBlock = ^(NSDictionary<CKRecordID *, CKRecord *> *records, NSError *error) {
            if (![records[root].recordID isEqual:root] ||
                ![error.domain isEqual:CKErrorDomain] || error.code != CKErrorPartialFailure)
                return reply(0, @"Expected the snapshot and per-record deletion results");
            NSDictionary *errors = error.userInfo[CKPartialErrorsByItemIDKey];
            for (CKRecordID *key in ids) {
                if ([key isEqual:root]) continue;
                NSError *item = errors[key];
                if (records[key] || ![item.domain isEqual:CKErrorDomain] || item.code != CKErrorUnknownItem)
                    return reply(0, [NSString stringWithFormat:@"Deletion unconfirmed for %@", key.recordName]);
            }
            if (records.count != 1 || errors.count != ids.count - 1)
                return reply(0, @"Unexpected CloudKit deletion results");
            [session verify:^(NSString *problem) { reply(!problem, problem); }];
        };
        if (![session submit:op]) reply(0, @"Deletion check interrupted");
    }
}
#endif
