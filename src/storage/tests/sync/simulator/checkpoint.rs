//! One local checkpoint per simulated database. Only the exact batch bytes
//! travel to the relay. The baseline and revision receipts stay on disk here.
use super::crypto::Position;
use super::{Connection, PortableSnapshot, Result, State, Upload, ensure, params};
use rusqlite::Transaction;

pub(super) struct Checkpoint {
    pub position: Position,
    pub base: State,
    pub upload: Option<Upload>,
}

impl Checkpoint {
    // Only the test harness opts in. A normal app database has no sync table.
    pub fn init(db: &mut Connection) -> Result<()> {
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE TABLE sync_checkpoint (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                cursor INTEGER NOT NULL CHECK(cursor>=0),
                previous BLOB NOT NULL CHECK(length(previous)=16),
                baseline BLOB NOT NULL,
                batch BLOB,
                receipts BLOB,
                CHECK((batch IS NULL) = (receipts IS NULL))
             ) STRICT;",
        )?;
        tx.execute(
            "INSERT INTO sync_checkpoint(singleton,cursor,previous,baseline) VALUES(1,0,zeroblob(16),?1)",
            [serde_json::to_vec(&State::default().snapshot()?)?],
        )?;
        tx.commit()?;
        Ok(())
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
