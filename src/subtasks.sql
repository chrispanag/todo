-- Existing todos remain top-level, with their original positions and revisions.
ALTER TABLE todos ADD COLUMN parent_id BLOB REFERENCES todos(id) CHECK(parent_id != id);
CREATE INDEX todo_children ON todos(parent_id) WHERE deleted = 0;

PRAGMA user_version = 3;
