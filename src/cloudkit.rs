//! Native Apple transport for the shared sync engine. Construct it only after
//! opt-in, in an app signed for the specified iCloud container and environment.
pub mod automatic;
pub mod manual;

use crate::sync::{AppendOutcome, Page, Transport};
use anyhow::{Context, Result, bail, ensure};
use block2::{DynBlock, RcBlock};
use futures_channel::oneshot;
use objc2::{extern_class, rc::Retained};
use objc2_foundation::{NSArray, NSData, NSObject, NSString};
use std::sync::Mutex;

#[cfg(test)]
pub(crate) mod tests;

extern_class!(
    #[unsafe(super(NSObject))]
    struct TDCloudSession;
);

// The native session is initialized before publication. Its account-change
// flag is atomic and each request owns its own records and completion block.
unsafe impl Send for TDCloudSession {}
unsafe impl Sync for TDCloudSession {}

type OpenReply = DynBlock<dyn Fn(*mut NSString, *mut NSString)>;
type PageReply = DynBlock<dyn Fn(i64, *mut NSArray<NSData>, *mut NSString)>;
type WriteReply = DynBlock<dyn Fn(i32, *mut NSString)>;

unsafe extern "C" {
    fn todos_cloud_create(identifier: &NSString) -> *mut TDCloudSession;
    fn todos_cloud_cancel(session: &TDCloudSession);
    fn todos_cloud_open(session: &TDCloudSession, reply: &OpenReply);
    fn todos_cloud_subscribe(session: &TDCloudSession);
    fn todos_cloud_take_push() -> bool;
    fn todos_cloud_fetch(session: &TDCloudSession, cursor: i64, reply: &PageReply);
    fn todos_cloud_compact(
        session: &TDCloudSession,
        original: &NSData,
        snapshot: &NSData,
        first: i64,
        end: i64,
        head: i64,
        reply: &WriteReply,
    );
    fn todos_cloud_append(
        session: &TDCloudSession,
        cursor: i64,
        bytes: &NSData,
        reply: &WriteReply,
    );
}

/// Must match the signed app's CloudKit environment. The two environments
/// hold independent histories even when the container identifier is the same.
#[derive(Clone, Copy)]
pub enum Environment {
    Development,
    Production,
}

pub struct CloudKitTransport {
    session: Retained<TDCloudSession>,
    scope: String,
    pub(crate) next_compaction: usize,
}

// CloudKit can finish on any queue, including after the Rust future has
// been dropped. The copied block owns its sender and no borrowed Rust data.
fn channel<T: Send + 'static>() -> (
    impl Fn(Result<T>) + Send + Sync,
    oneshot::Receiver<Result<T>>,
) {
    let (tx, rx) = oneshot::channel();
    let tx = Mutex::new(Some(tx));
    (
        move |value| {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(value);
            }
        },
        rx,
    )
}

// The native bridge provides borrowed Foundation objects until the block
// returns. Only owned Rust values cross the channel.
unsafe fn check(error: *mut NSString) -> Result<()> {
    if let Some(message) = unsafe { error.as_ref() } {
        bail!("{message}");
    }
    Ok(())
}

// An abandoned request poisons this session. A later pass reconnects and
// reconciles any staged upload, including a save that raced cancellation.
async fn response<T>(session: &TDCloudSession, receive: oneshot::Receiver<Result<T>>) -> Result<T> {
    struct Pending<'a>(Option<&'a TDCloudSession>);
    impl Drop for Pending<'_> {
        fn drop(&mut self) {
            if let Some(session) = self.0 {
                unsafe { todos_cloud_cancel(session) };
            }
        }
    }
    let mut pending = Pending(Some(session));
    let result = receive.await?;
    pending.0 = None;
    result
}

impl CloudKitTransport {
    fn subscribe(&self) {
        unsafe { todos_cloud_subscribe(&self.session) }
    }

    /// Resolve the signed-in user and ensure the private TodosSyncV1 zone
    /// supports atomic saves. Reconnect after an iCloud account change.
    pub async fn connect(identifier: &str, environment: Environment) -> Result<Self> {
        ensure!(
            identifier.starts_with("iCloud.")
                && identifier.len() > 7
                && identifier
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')),
            "invalid iCloud container identifier"
        );
        let session =
            unsafe { Retained::from_raw(todos_cloud_create(&NSString::from_str(identifier))) }
                .context("CloudKit container unavailable. Check the app's iCloud entitlements.")?;
        Self::open(session, identifier, environment).await
    }

    async fn open(
        session: Retained<TDCloudSession>,
        identifier: &str,
        environment: Environment,
    ) -> Result<Self> {
        let (send, receive) = channel();
        {
            let reply = RcBlock::new(move |user: *mut NSString, error| {
                send(unsafe { check(error) }.and_then(|_| {
                    let account = unsafe { user.as_ref() }.context("missing iCloud account")?;
                    ensure!(!account.is_empty(), "missing iCloud account");
                    Ok(account.to_string())
                }));
            });
            unsafe { todos_cloud_open(&session, &reply) };
        }
        let account = response(&session, receive).await?;
        let environment = match environment {
            Environment::Development => "development",
            Environment::Production => "production",
        };
        let scope =
            serde_json::to_string(&("CloudKit", identifier, environment, "TodosSyncV1", account))?;
        Ok(Self {
            session,
            scope,
            next_compaction: crate::sync::compaction::INTERVAL,
        })
    }

    pub(crate) async fn replace_prefix(
        &mut self,
        original: &[u8],
        snapshot: &[u8],
        first: usize,
        end: usize,
        head: usize,
    ) -> Result<()> {
        let (send, receive) = channel();
        {
            let reply = RcBlock::new(move |saved: i32, error| {
                send(unsafe { check(error) }.and_then(|_| {
                    ensure!(saved != 0, "CloudKit history changed during compaction");
                    Ok(())
                }));
            });
            unsafe {
                todos_cloud_compact(
                    &self.session,
                    &NSData::with_bytes(original),
                    &NSData::with_bytes(snapshot),
                    first.try_into()?,
                    end.try_into()?,
                    head.try_into()?,
                    &reply,
                );
            }
        }
        response(&self.session, receive).await
    }
}

impl Transport for CloudKitTransport {
    fn scope(&self) -> &str {
        &self.scope
    }

    async fn fetch(&self, cursor: usize) -> Result<Page> {
        let (send, receive) = channel();
        {
            let reply = RcBlock::new(move |head: i64, records: *mut NSArray<NSData>, error| {
                send(unsafe { check(error) }.and_then(|_| {
                    let array = unsafe { records.as_ref() }.context("missing CloudKit page")?;
                    let batches = array.iter().map(|data| data.to_vec()).collect();
                    Ok(Page {
                        head: usize::try_from(head)?,
                        batches,
                    })
                }));
            });
            unsafe { todos_cloud_fetch(&self.session, i64::try_from(cursor)?, &reply) };
        }
        response(&self.session, receive).await
    }

    async fn append(&mut self, cursor: usize, ciphertext: &[u8]) -> Result<AppendOutcome> {
        ensure!(cursor < i64::MAX as usize, "CloudKit cursor overflow");
        ensure!(!ciphertext.is_empty(), "empty CloudKit batch");
        let (send, receive) = channel();
        {
            let reply = RcBlock::new(move |saved: i32, error| {
                send(unsafe { check(error) }.map(|_| saved != 0));
            });
            unsafe {
                todos_cloud_append(
                    &self.session,
                    cursor as i64,
                    &NSData::with_bytes(ciphertext),
                    &reply,
                )
            };
        }
        if response(&self.session, receive).await? {
            return Ok(AppendOutcome::Accepted);
        }
        // An occupied slot or a concurrent change-tag failure can also be
        // a retry after a lost response. Only the exact bytes decide.
        let page = self.fetch(cursor).await?;
        let actual = page
            .batches
            .first()
            .context("CloudKit conflict without an occupied slot")?;
        // An intervening prefix replacement needs authenticated receipt
        // reconciliation in the engine on the next pull.
        ensure!(
            !crate::sync::compaction::is_snapshot(actual),
            "History compacted during upload. Retry sync."
        );
        Ok(if actual == ciphertext {
            AppendOutcome::Accepted
        } else {
            AppendOutcome::Conflict
        })
    }
}
