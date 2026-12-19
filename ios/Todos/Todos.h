#include <stdbool.h>
// Use each session serially. Both calls return NULL on success, otherwise an
// owned UTF-8 error. Free every non-null error and JSON result with todos_free.
// Close each successfully opened session exactly once.
typedef struct TodosSession TodosSession;
char * _Nullable todos_open(const char * _Nonnull folder, bool window, TodosSession * _Nullable * _Nonnull out);
bool todos_wait_for_writer(const char * _Nonnull folder);
char * _Nullable todos_run(TodosSession * _Nonnull session, const char * _Nonnull request, bool * _Nonnull busy,
                           char * _Nullable * _Nonnull out);
void todos_free(char * _Nonnull string);
void todos_close(TodosSession * _Nonnull session);

// Independent of the todo session. Free any returned error with todos_free.
char * _Nullable todos_pair(const char * _Nonnull qr, const char * _Nonnull code);
char * _Nullable todos_recover_pairing(const char * _Nonnull folder, const char * _Nonnull qr, const char * _Nonnull code);
// 1 when a sync key is present, 0 when absent, -1 if Keychain is unavailable.
int todos_pair_status(void);

// 0 for local builds, 1 for CloudKit development, 2 for production.
int todos_sync_mode(void);
#ifdef __OBJC__
@class NSDictionary;
_Bool todos_cloud_push(NSDictionary * _Nonnull info);
#endif
// Background push delivery. 1 for changed, 0 for no work, -1 for failure.
int todos_sync_notification(const char * _Nonnull folder, double seconds);
// Local queue check. Use the same serialization as todos_run.
int todos_sync_due(const TodosSession * _Nonnull session, int activated);
// Blocking. Call on a background queue and release any error with todos_free.
char * _Nullable todos_sync_now(const char * _Nonnull folder);
char * _Nullable todos_sync_automatic(const char * _Nonnull folder);
