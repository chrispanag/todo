//! Native Apple transport for the shared sync engine. Construct it only after
//! opt-in, in an app signed for the specified iCloud container and environment.
pub mod automatic;
pub mod manual;

use crate::sync::{AppendOutcome, Page, Transport};
use anyhow::{Context, Result, bail, ensure};
use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchQoS, DispatchQueue, DispatchTime, GlobalQueueIdentifier};
use futures_channel::oneshot;
use objc2::{extern_class, rc::Retained};
use objc2_foundation::{NSArray, NSData, NSObject, NSString};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[cfg(all(test, target_os = "macos"))]
pub(crate) mod development;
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
type PageReply = DynBlock<dyn Fn(i64, *mut NSArray<NSData>, *mut NSString, *mut NSString)>;
type WriteReply = DynBlock<dyn Fn(i32, *mut NSString)>;

unsafe extern "C" {
    fn todos_cloud_create(identifier: &NSString) -> *mut TDCloudSession;
    fn todos_cloud_session_zone(session: &TDCloudSession) -> *const NSString;
    fn todos_cloud_cancel(session: &TDCloudSession);
    fn todos_cloud_open(session: &TDCloudSession, reply: &OpenReply);
    fn todos_cloud_subscribe(session: &TDCloudSession);
    fn todos_cloud_take_push() -> u8;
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

#[derive(Default)]
struct HeadCache {
    version: Option<String>,
    verified: Option<(usize, [u8; 16], Instant)>,
}

impl HeadCache {
    fn observe(&mut self, version: Option<String>) {
        if version.is_none() || version != self.version {
            self.verified = None;
        }
        self.version = version;
    }
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub struct CloudKitTransport {
    request_timeout: Duration,
    head: Mutex<HeadCache>,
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
async fn response<T>(
    session: &TDCloudSession,
    mut receive: oneshot::Receiver<Result<T>>,
    timeout: Duration,
) -> Result<T> {
    use std::{future::poll_fn, pin::Pin, task::Poll};
    struct Pending<'a>(Option<&'a TDCloudSession>);
    impl Drop for Pending<'_> {
        fn drop(&mut self) {
            if let Some(session) = self.0 {
                unsafe { todos_cloud_cancel(session) };
            }
        }
    }
    let mut pending = Pending(Some(session));
    // Bound each callback independently so a large history can keep paging.
    // The timer owns only a signal, never the session or the response data.
    let (alarm, mut expired) = oneshot::channel();
    DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Default,
    ))
    .after(
        DispatchTime::try_from(timeout).expect("bounded request timeout"),
        move || {
            let _ = alarm.send(());
        },
    )
    .map_err(|_| anyhow::anyhow!("Could not schedule CloudKit timeout."))?;
    let result = poll_fn(|cx| {
        if let Poll::Ready(reply) = Pin::new(&mut receive).poll(cx) {
            return Poll::Ready(reply.context("CloudKit dropped its response."));
        }
        if Pin::new(&mut expired).poll(cx).is_ready() {
            return Poll::Ready(Err(anyhow::anyhow!("CloudKit request timed out.")));
        }
        Poll::Pending
    })
    .await?;
    pending.0 = None;
    result
}

fn history_scope(
    identifier: &str,
    environment: Environment,
    zone: &str,
    account: &str,
) -> Result<String> {
    let environment = match environment {
        Environment::Development => "development",
        Environment::Production => "production",
    };
    Ok(serde_json::to_string(&(
        "CloudKit",
        identifier,
        environment,
        zone,
        account,
    ))?)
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
        let account = response(&session, receive, REQUEST_TIMEOUT).await?;
        // The session owns this immutable zone ID through the conversion.
        let zone = unsafe { todos_cloud_session_zone(&session).as_ref() }
            .context("missing CloudKit zone")?
            .to_string();
        let scope = history_scope(identifier, environment, &zone, &account)?;
        Ok(Self {
            session,
            scope,
            request_timeout: REQUEST_TIMEOUT,
            head: Mutex::default(),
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
        response(&self.session, receive, self.request_timeout).await
    }
}

impl Transport for CloudKitTransport {
    fn scope(&self) -> &str {
        &self.scope
    }

    fn tip_verified(&self, cursor: usize, tag: [u8; 16]) -> bool {
        self.head
            .lock()
            .unwrap()
            .verified
            .is_some_and(|(n, previous, when)| {
                n == cursor && previous == tag && when.elapsed() < Duration::from_secs(60)
            })
    }

    fn remember_tip(&self, cursor: usize, tag: [u8; 16]) {
        let mut head = self.head.lock().unwrap();
        if head.version.is_some() {
            head.verified = Some((cursor, tag, Instant::now()));
        }
    }

    async fn fetch(&self, cursor: usize) -> Result<Page> {
        let (send, receive) = channel();
        {
            let reply = RcBlock::new(
                move |head: i64, records: *mut NSArray<NSData>, version: *mut NSString, error| {
                    send(unsafe { check(error) }.and_then(|_| {
                        let array = unsafe { records.as_ref() }.context("missing CloudKit page")?;
                        let batches = array.iter().map(|data| data.to_vec()).collect();
                        let version = unsafe { version.as_ref() }.map(|v| v.to_string());
                        Ok((
                            Page {
                                head: usize::try_from(head)?,
                                batches,
                            },
                            version,
                        ))
                    }));
                },
            );
            unsafe { todos_cloud_fetch(&self.session, i64::try_from(cursor)?, &reply) };
        }
        let (page, version) = response(&self.session, receive, self.request_timeout).await?;
        self.head.lock().unwrap().observe(version);
        Ok(page)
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
        if response(&self.session, receive, self.request_timeout).await? {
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
