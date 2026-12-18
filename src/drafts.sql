-- Quick Add can stay open behind an edit on iOS. Neither draft is a
-- published todo, and both must survive changes to the original row.
CREATE TABLE drafts (
    view_name TEXT NOT NULL CHECK(view_name IN ('Personal', 'Work')),
    editing INTEGER NOT NULL CHECK(editing IN (0, 1)),
    body TEXT NOT NULL,
    PRIMARY KEY (view_name, editing)
) STRICT, WITHOUT ROWID;

PRAGMA user_version = 4;
