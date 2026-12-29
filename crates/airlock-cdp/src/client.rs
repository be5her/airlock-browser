//! Multiplexed CDP client over a pair of byte pipes.
//!
//! Messages are NUL-delimited JSON. One OS thread reads, one writes; callers get
//! futures. Requests are written in the order `call` is invoked, so callers can
//! pipeline several commands without awaiting each one.

use std::collections::HashMap;
use std::fs::File;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot, watch};

#[derive(Debug, thiserror::Error, Clone)]
pub enum CdpError {
    #[error("browser connection closed")]
    Closed,
    #[error("CDP call {0} timed out")]
    Timeout(String),
    #[error("{method}: {message} ({code})")]
    Protocol {
        method: String,
        code: i64,
        message: String,
    },
}

impl CdpError {
    /// The execution context or target went away underneath us, which during a
    /// navigation is expected and retryable.
    pub fn is_context_lost(&self) -> bool {
        match self {
            CdpError::Protocol { message, .. } => {
                message.contains("Cannot find context")
                    || message.contains("context was destroyed")
                    || message.contains("Inspected target navigated or closed")
                    || message.contains("uniqueContextId not found")
                    || message.contains("No frame")
                    || message.contains("Frame with the given")
                    || message.contains("Session with given id not found")
            }
            _ => false,
        }
    }
}

/// An event emitted by the browser.
#[derive(Debug)]
pub struct Event {
    /// `None` for browser-level events.
    pub session: Option<Arc<str>>,
    pub method: String,
    pub params: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Incoming {
    id: Option<u64>,
    method: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Value,
    error: Option<IncomingError>,
    session_id: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct IncomingError {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

struct Pending {
    method: String,
    tx: oneshot::Sender<Result<Value, CdpError>>,
}

struct Shared {
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Pending>>,
    out: std::sync::mpsc::Sender<Vec<u8>>,
    events_received: AtomicU64,
    events_handled: AtomicU64,
    /// Told about every handled event.
    handled: Notify,
    closed: AtomicBool,
    closed_tx: watch::Sender<bool>,
}

impl Shared {
    fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            for (_, p) in self.pending.lock().drain() {
                let _ = p.tx.send(Err(CdpError::Closed));
            }
            let _ = self.closed_tx.send(true);
            self.handled.notify_waiters();
        }
    }
}

#[derive(Clone)]
pub struct Cdp {
    shared: Arc<Shared>,
}

/// Default ceiling for one protocol call. Long waits are built from short calls.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

impl Cdp {
    /// Takes ownership of the pipe ends and starts the IO threads.
    pub fn new(reader: File, writer: File) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (out_tx, out_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (closed_tx, _) = watch::channel(false);
        let shared = Arc::new(Shared {
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            out: out_tx,
            events_received: AtomicU64::new(0),
            events_handled: AtomicU64::new(0),
            handled: Notify::new(),
            closed: AtomicBool::new(false),
            closed_tx,
        });

        let weak = Arc::downgrade(&shared);
        std::thread::Builder::new()
            .name("cdp-write".into())
            .spawn(move || {
                let mut writer = writer;
                while let Ok(msg) = out_rx.recv() {
                    if writer.write_all(&msg).is_err() {
                        if let Some(s) = weak.upgrade() {
                            s.close();
                        }
                        break;
                    }
                }
            })
            .expect("spawn cdp writer");

        let weak = Arc::downgrade(&shared);
        std::thread::Builder::new()
            .name("cdp-read".into())
            .spawn(move || {
                let mut reader = BufReader::with_capacity(256 * 1024, reader);
                let mut buf = Vec::with_capacity(64 * 1024);
                loop {
                    buf.clear();
                    match reader.read_until(0, &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if buf.last() == Some(&0) {
                        buf.pop();
                    }
                    let Some(shared) = weak.upgrade() else { break };
                    let msg: Incoming = match serde_json::from_slice(&buf) {
                        Ok(m) => m,
                        Err(e) => {
                            tracing::warn!("undecodable CDP message: {e}");
                            continue;
                        }
                    };
                    // Don't let one huge response pin its buffer forever.
                    if buf.capacity() > 8 * 1024 * 1024 {
                        buf = Vec::with_capacity(64 * 1024);
                    }
                    if let Some(id) = msg.id {
                        let pending = shared.pending.lock().remove(&id);
                        if let Some(p) = pending {
                            let res = match msg.error {
                                Some(e) => Err(CdpError::Protocol {
                                    method: p.method,
                                    code: e.code,
                                    message: e.message,
                                }),
                                None => Ok(msg.result),
                            };
                            let _ = p.tx.send(res);
                        }
                    } else if let Some(method) = msg.method {
                        shared.events_received.fetch_add(1, Ordering::SeqCst);
                        let _ = event_tx.send(Event {
                            session: msg.session_id,
                            method,
                            params: msg.params,
                        });
                    }
                }
                if let Some(s) = weak.upgrade() {
                    s.close();
                }
            })
            .expect("spawn cdp reader");

        (Self { shared }, event_rx)
    }

    /// Sends a command immediately; the returned future only waits for the reply.
    pub fn call(&self, session: Option<&str>, method: &str, params: Value) -> Call {
        self.call_with_timeout(session, method, params, CALL_TIMEOUT)
    }

    pub fn call_with_timeout(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Call {
        let (tx, rx) = oneshot::channel();
        let (id, bytes) = self.encode(session, method, params);

        self.shared.pending.lock().insert(
            id,
            Pending {
                method: method.to_string(),
                tx,
            },
        );
        // Checked after the insert so a concurrent close cannot strand the entry.
        if (self.shared.closed.load(Ordering::SeqCst) || self.shared.out.send(bytes).is_err())
            && let Some(p) = self.shared.pending.lock().remove(&id)
        {
            let _ = p.tx.send(Err(CdpError::Closed));
        }
        Call {
            id,
            method: method.to_string(),
            shared: self.shared.clone(),
            rx,
            timeout,
            sleep: None,
            sent: Instant::now(),
        }
    }

    /// Sends a command whose reply nobody needs.
    pub fn send(&self, session: Option<&str>, method: &str, params: Value) {
        let (_, bytes) = self.encode(session, method, params);
        let _ = self.shared.out.send(bytes);
    }

    fn encode(&self, session: Option<&str>, method: &str, params: Value) -> (u64, Vec<u8>) {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = s.into();
        }
        let mut bytes = serde_json::to_vec(&msg).expect("json");
        bytes.push(0);
        (id, bytes)
    }

    /// Called by the event consumer after each event.
    pub fn event_handled(&self) {
        self.shared.events_handled.fetch_add(1, Ordering::SeqCst);
        self.shared.handled.notify_waiters();
    }

    /// Resolves once every event received so far has been handled. The browser
    /// sends events before the reply to a later command, so after awaiting a reply
    /// this guarantees that state derived from events is at least that recent.
    pub async fn caught_up(&self) {
        let target = self.shared.events_received.load(Ordering::SeqCst);
        loop {
            // Listening before looking, so that nothing falls in between.
            let mut handled = std::pin::pin!(self.shared.handled.notified());
            handled.as_mut().enable();
            if self.shared.events_handled.load(Ordering::SeqCst) >= target || self.is_closed() {
                return;
            }
            handled.await;
        }
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// Resolves once the browser has gone away.
    pub async fn closed(&self) {
        let mut rx = self.shared.closed_tx.subscribe();
        if self.is_closed() {
            return;
        }
        let _ = rx.wait_for(|c| *c).await;
    }
}

pub struct Call {
    id: u64,
    method: String,
    shared: Arc<Shared>,
    rx: oneshot::Receiver<Result<Value, CdpError>>,
    timeout: Duration,
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
    sent: Instant,
}

impl Future for Call {
    type Output = Result<Value, CdpError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Poll::Ready(r) = Pin::new(&mut self.rx).poll(cx) {
            let us = self.sent.elapsed().as_micros() as u64;
            tracing::trace!(target: "airlock::timing", what = "cdp", id = self.method, us);
            return Poll::Ready(r.unwrap_or(Err(CdpError::Closed)));
        }
        let timeout = self.timeout;
        let sleep = self
            .sleep
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(timeout)));
        if sleep.as_mut().poll(cx).is_ready() {
            self.shared.pending.lock().remove(&self.id);
            return Poll::Ready(Err(CdpError::Timeout(self.method.clone())));
        }
        Poll::Pending
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        // A dropped call must not leak its slot if the reply never comes.
        self.shared.pending.lock().remove(&self.id);
    }
}
