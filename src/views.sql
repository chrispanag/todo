-- Version 1 rows (including tombstones) keep their slots and revisions.
ALTER TABLE todos ADD COLUMN view_name TEXT NOT NULL DEFAULT 'Personal'
    CHECK(view_name IN ('Personal', 'Work'));
CREATE INDEX visible_todos ON todos(view_name, position) WHERE deleted = 0;

CREATE TABLE preferences (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    last_view TEXT NOT NULL CHECK(last_view IN ('Personal', 'Work'))
) STRICT;
INSERT INTO preferences VALUES (1, 'Personal');

PRAGMA user_version = 2;
