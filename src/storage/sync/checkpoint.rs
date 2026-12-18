//! Only the exact batch bytes travel to the transport. The baseline and
//! revision receipts stay in the local database.
use super::crypto::Position;
use super::{State, Upload};
use crate::model::portable::PortableSnapshot;
use anyhow::{Result, ensure};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

pub(super) struct Checkpoint {
    pub position: Position,
    pub base: State,
    pub upload: Option<Upload>,
}

impl Checkpoint {
    // Create a checkpoint only on explicit enrollment. An existing checkpoint
    // must match this account and key, even when its cursor is still zero.
    pub fn init(db: &mut Connection, scope: &[u8]) -> Result<()> {
        ensure!(scope.len() == 32, "invalid sync scope");
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if super::enrolled(&tx)? {
            let matches: bool = tx.query_row(
                "SELECT scope=?1 FROM sync_checkpoint WHERE singleton=1",
                [scope],
                |row| row.get(0),
            )?;
            ensure!(
                matches,
                "sync checkpoint belongs to a different account or key"
            );
            Self::read(&tx)?;
            tx.commit()?;
            return Ok(());
        }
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

        // A restored snapshot can have no pending edits but still contains
        // live rows and tombstones unknown to the empty sync baseline.
        tx.execute_batch(
            "INSERT INTO pending_changes(todo_id,revision)
                SELECT id,revision FROM todos WHERE true
                ON CONFLICT(todo_id) DO UPDATE SET revision=excluded.revision;
             UPDATE change_tracking SET outline_pending=1 WHERE EXISTS(SELECT 1 FROM todos);",
        )?;
        tx.commit()?;
        Ok(())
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
        let mut base = State::default();
        for t in snapshot.todos() {
            base.rows.insert(t.id, Some(t.clone()));
        }
        for &id in snapshot.deleted() {
            base.rows.insert(id, None);
        }
        base.outline = snapshot.outline().to_vec();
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

    pub fn advance(tx: &Transaction<'_>, position: Position, base: &State) -> Result<()> {
        let changed = tx.execute(
            "UPDATE sync_checkpoint SET cursor=?1,baseline=?2,previous=?3,batch=NULL,receipts=NULL
             WHERE cursor < ?1",
            params![
                i64::try_from(position.cursor)?,
                serde_json::to_vec(&base.snapshot()?)?,
                position.previous.as_slice()
            ],
        )?;
        ensure!(changed == 1, "checkpoint did not advance");
        Ok(())
    }
}
