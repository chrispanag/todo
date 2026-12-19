#import <CloudKit/CloudKit.h>

// The Rust owner holds one strong reference. In-flight operations retain
// the session and copy the completion block until their last callback.
@interface TDCloudSession : NSObject
- (instancetype)initWithContainer:(CKContainer *)container;
@end

typedef void (^TDOpenReply)(NSString *account, NSString *error);
typedef void (^TDPageReply)(int64_t head, NSArray<NSData *> *batches, NSString *version, NSString *error);
typedef void (^TDWriteReply)(int32_t saved, NSString *error);

TDCloudSession *todos_cloud_create(NSString *identifier) NS_RETURNS_RETAINED;
NSString *todos_cloud_session_zone(TDCloudSession *session);
NSString *todos_delivery_zone(void);
void todos_cloud_cancel(TDCloudSession *session);
void todos_cloud_open(TDCloudSession *session, TDOpenReply reply);
double todos_cloud_retry_after(void);
void todos_cloud_subscribe(TDCloudSession *session);
bool todos_cloud_push(NSDictionary *info);
uint8_t todos_cloud_take_push(void);
bool todos_delivery_subscribed(void);
void todos_cloud_fetch(TDCloudSession *session, int64_t cursor, TDPageReply reply);
void todos_cloud_compact(TDCloudSession *session, NSData *original, NSData *snapshot,
                         int64_t first, int64_t end, int64_t head, TDWriteReply reply);
void todos_cloud_append(TDCloudSession *session, int64_t cursor, NSData *bytes, TDWriteReply reply);
