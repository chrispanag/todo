//! Only the exact batch bytes travel to the transport. The baseline and
//! revision receipts stay in the local database.
use super::crypto::Position;
use super::{State, Upload};
use crate::model::portable::PortableSnapshot;
use anyhow::{Result, ensure};
use rusqlite::{Connection, Transaction, params};

#[cfg(any(feature = "ios", test))]
impl super::Store {
    pub(crate) fn checkpoint_scope(&self) -> Result<Option<[u8; 32]>> {
        if !super::enrolled(&self.db)? {
            return Ok(None);
        }
        Ok(Some(self.db.query_row(
            "SELECT scope FROM sync_checkpoint WHERE singleton=1",
            [],
            |row| row.get(0),
        )?))
    }
}

#[derive(Default)]
pub(super) struct Checkpoint {
    pub position: Position,
    pub base: State,
    pub upload: Option<Upload>,
}

impl Checkpoint {
    pub fn check_scope(db: &Connection, scope: &[u8]) -> Result<()> {
        let matches: bool = db.query_row(
            "SELECT scope=?1 FROM sync_checkpoint WHERE singleton=1",
            [scope],
            |row| row.get(0),
        )?;
        ensure!(
            matches,
            "sync checkpoint belongs to a different account or key"
        );
        Ok(())
    }

    // Only after validating the first history. Roll enrollment back together
    // with the initial merge if installation fails.
    pub fn init(tx: &Transaction<'_>, scope: &[u8]) -> Result<()> {
        ensure!(
            !super::enrolled(tx)?,
            "another worker enrolled this database"
        );
        tx.execute_batch(
            "CREATE TABLE sync_checkpoint (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                scope BLOB NOT NULL CHECK(length(scope)=32),
                cursor INTEGER NOT NULL CHECK(cursor>=0),
                previous BLOB NOT NULL CHECK(length(previous)=16),
                baseline BLOB NOT NULL,
                batch BLOB,
                receipts BLOB,
                CHECK((batch IS NULL) = (receipts IS NULL))
             ) STRICT;",
        )?;
        tx.execute(
            "INSERT INTO sync_checkpoint(singleton,scope,cursor,previous,baseline)
             VALUES(1,?1,0,zeroblob(16),?2)",
            params![scope, serde_json::to_vec(&State::default().snapshot()?)?],
        )?;

        crate::storage::Store::track_sync_queue(tx)?;
        // A restored snapshot can have no pending edits but still contains
        // live rows and tombstones unknown to the empty sync baseline.
        tx.execute_batch(
            "INSERT INTO pending_changes(todo_id,revision)
                SELECT id,revision FROM todos WHERE true
                ON CONFLICT(todo_id) DO UPDATE SET revision=excluded.revision;
             UPDATE change_tracking SET outline_pending=1 WHERE EXISTS(SELECT 1 FROM todos);",
        )?;
        Ok(())
    }

    pub fn position(db: &Connection) -> Result<Position> {
        let (cursor, previous): (i64, Vec<u8>) = db.query_row(
            "SELECT cursor,previous FROM sync_checkpoint WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Position {
            cursor: cursor.try_into()?,
            previous: previous.as_slice().try_into()?,
        })
    }

    pub fn cursor(db: &Connection) -> Result<usize> {
        let cursor: i64 = db.query_row(
            "SELECT cursor FROM sync_checkpoint WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(cursor)?)
    }

    pub fn read(db: &Connection) -> Result<Self> {
        let mut stmt = db.prepare_cached(
            "SELECT cursor,baseline,batch,receipts,previous FROM sync_checkpoint WHERE singleton=1",
        )?;
        let mut rows = stmt.query([])?;
        let row = rows.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let cursor = usize::try_from(row.get::<_, i64>(0)?)?;
        let snapshot: PortableSnapshot = serde_json::from_slice(row.get_ref(1)?.as_blob()?)?;
        let base = State::from_snapshot(&snapshot);
        let upload = match row.get::<_, Option<Vec<u8>>>(2)? {
            None => None,
            Some(bytes) => {
                let receipts = serde_json::from_slice(row.get_ref(3)?.as_blob()?)?;
                Some(Upload {
                    cursor,
                    bytes,
                    receipts,
                })
            }
        };
        let previous = row.get_ref(4)?.as_blob()?.try_into()?;
        ensure!(
            cursor != 0 || (previous == [0; 16] && base.rows.is_empty()),
            "invalid initial sync checkpoint"
        );
        Ok(Self {
            position: Position { cursor, previous },
            base,
            upload,
        })
    }

    pub fn stage(tx: &Transaction<'_>, upload: &Upload) -> Result<()> {
        let changed = tx.execute(
            "UPDATE sync_checkpoint SET batch=?1,receipts=?2
             WHERE cursor=?3 AND batch IS NULL",
            params![
                upload.bytes,
                serde_json::to_vec(&upload.receipts)?,
                i64::try_from(upload.cursor)?
            ],
        )?;
        ensure!(changed == 1, "upload already staged or cursor changed");
        Ok(())
    }

    pub fn advance(tx: &Transaction<'_>, position: Position, baseline: &[u8]) -> Result<()> {
        let changed = tx.execute(
            "UPDATE sync_checkpoint SET cursor=?1,baseline=?2,previous=?3,batch=NULL,receipts=NULL
             WHERE cursor < ?1",
            params![
                i64::try_from(position.cursor)?,
                baseline,
                position.previous.as_slice()
            ],
        )?;
        ensure!(changed == 1, "checkpoint did not advance");
        Ok(())
    }
}
