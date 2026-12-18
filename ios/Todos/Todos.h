#include <stdbool.h>
// Use each session serially. Both calls return NULL on success, otherwise an
// owned UTF-8 error. Free every non-null error and JSON result with todos_free.
// Close each successfully opened session exactly once.
typedef struct TodosSession TodosSession;
char * _Nullable todos_open(const char * _Nonnull folder, bool window, TodosSession * _Nullable * _Nonnull out);
char * _Nullable todos_run(TodosSession * _Nonnull session, const char * _Nonnull request,
                           char * _Nullable * _Nonnull out);
void todos_free(char * _Nonnull string);
void todos_close(TodosSession * _Nonnull session);

// Independent of the todo session. Free any returned error with todos_free.
char * _Nullable todos_pair(const char * _Nonnull qr, const char * _Nonnull code);
// 1 when a sync key is present, 0 when absent, -1 if Keychain is unavailable.
int todos_pair_status(void);
