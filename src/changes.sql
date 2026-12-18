-- Version 4 recorded a revision for every affected row, including moves.
-- Keep those pending rows and conservatively include the outline once.
-- The store ID is local and never travels in a portable snapshot.
CREATE TABLE change_tracking (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    store_id BLOB NOT NULL CHECK(length(store_id) = 16),
    outline_revision INTEGER NOT NULL CHECK(outline_revision > 0),
    outline_pending INTEGER NOT NULL CHECK(outline_pending IN (0, 1))
) STRICT;
INSERT INTO change_tracking
    SELECT 1, randomblob(16), 1, EXISTS(SELECT 1 FROM pending_changes);

-- The original insert trigger queues new content. For updates, compare
-- nullable values with IS NOT. A move alone needs no new content upload,
-- but an already pending row must still follow its latest local revision.
DROP TRIGGER todo_updated;
CREATE TRIGGER todo_updated AFTER UPDATE ON todos
WHEN (OLD.title, OLD.description, OLD.deadline, OLD.done, OLD.deleted)
     IS NOT (NEW.title, NEW.description, NEW.deadline, NEW.done, NEW.deleted)
     OR EXISTS(SELECT 1 FROM pending_changes WHERE todo_id = NEW.id)
BEGIN
    INSERT INTO pending_changes VALUES (NEW.id, NEW.revision)
    ON CONFLICT(todo_id) DO UPDATE SET revision = excluded.revision;
END;

-- The complete outline is one record, even when a move rotates many slots.
-- Never reuse its revision after acknowledgement.
CREATE TRIGGER outline_inserted AFTER INSERT ON todos WHEN NEW.deleted = 0 BEGIN
    UPDATE change_tracking SET outline_pending = 1, outline_revision = outline_revision + 1;
END;

CREATE TRIGGER outline_updated AFTER UPDATE ON todos
WHEN (OLD.position, OLD.parent_id, OLD.view_name, OLD.deleted)
     IS NOT (NEW.position, NEW.parent_id, NEW.view_name, NEW.deleted)
BEGIN
    UPDATE change_tracking SET outline_pending = 1, outline_revision = outline_revision + 1;
END;

PRAGMA user_version = 5;
