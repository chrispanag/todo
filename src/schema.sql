CREATE TABLE todos (
    position INTEGER PRIMARY KEY,
    id BLOB NOT NULL UNIQUE CHECK(length(id) = 16),
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    deadline TEXT,
    done INTEGER NOT NULL CHECK(done IN (0, 1)),
    deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0, 1))
) STRICT;

-- One pending revision per todo. A future sync worker can acknowledge a
-- specific (todo_id, revision) without clearing a newer change.
CREATE TABLE pending_changes (
    todo_id BLOB PRIMARY KEY REFERENCES todos(id),
    revision INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TRIGGER todo_inserted AFTER INSERT ON todos BEGIN
    INSERT INTO pending_changes VALUES (NEW.id, NEW.revision);
END;

CREATE TRIGGER todo_updated AFTER UPDATE ON todos BEGIN
    INSERT INTO pending_changes VALUES (NEW.id, NEW.revision)
    ON CONFLICT(todo_id) DO UPDATE SET revision = excluded.revision;
END;

PRAGMA user_version = 1;
