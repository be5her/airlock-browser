//! Where the time of a step goes, for `examples/workflow.rs`. Without a subscriber that
//! asks for this target the events cost next to nothing.

use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::redact;

pub(crate) const TARGET: &str = "airlock::timing";

/// Reports how long it lived.
pub(crate) struct Timed(&'static str, Instant);

pub(crate) fn timed(what: &'static str) -> Timed {
    Timed(what, Instant::now())
}

impl Drop for Timed {
    fn drop(&mut self) {
        took(self.0, self.1.elapsed());
    }
}

pub(crate) fn took(what: &'static str, time: Duration) {
    let us = time.as_micros() as u64;
    tracing::trace!(target: TARGET, what, us);
}

/// A request of a tab was sent. `waited` says whether the step waits for it.
pub(crate) fn sent(tab: u32, id: &str, kind: &str, waited: bool, r: &Value) {
    let method = r["method"].as_str();
    let priority = r["initialPriority"].as_str();
    tracing::trace!(target: TARGET, what = "sent", tab, id, kind, waited, method, url = r["url"].as_str().map(redact::url), priority);
}

/// The answer to a request began.
pub(crate) fn answered(id: &str, r: &Value) {
    let t = &r["timing"];
    let ms = |from: &str, to: &str| match (t[from].as_f64(), t[to].as_f64()) {
        (Some(a), Some(b)) if a >= 0.0 => (b - a) as u64,
        _ => 0,
    };
    let (connect, tls) = (ms("connectStart", "connectEnd"), ms("sslStart", "sslEnd"));
    let server = ms("sendEnd", "receiveHeadersEnd");
    tracing::trace!(target: TARGET, what = "answered", id, connect, tls, server);
}

/// The step does not wait for this request any longer.
pub(crate) fn gave_up(id: &str) {
    tracing::trace!(target: TARGET, what = "gave up", id);
}

pub(crate) fn over(id: &str) {
    tracing::trace!(target: TARGET, what = "over", id);
}

/// The step looks at this tab.
pub(crate) fn on_tab(tab: u32) {
    tracing::trace!(target: TARGET, what = "tab", tab);
}

/// Whether to read the page all the time, to learn when its text changes.
pub(crate) fn probing() -> bool {
    tracing::enabled!(target: "airlock::probe", tracing::Level::TRACE)
}

/// What the page said when it was last read, as a number, and how long reading took.
pub(crate) fn text(tab: u32, lines: &[String], time: Duration) {
    let mut h = std::hash::DefaultHasher::new();
    lines.hash(&mut h);
    let (text, us) = (h.finish(), time.as_micros() as u64);
    tracing::trace!(target: TARGET, what = "text", tab, text, us);
}

/// Splits a wait into the reasons for it.
pub(crate) struct Reasons {
    last: Instant,
    spent: [Duration; Why::ALL.len()],
}

#[derive(Clone, Copy)]
pub(crate) enum Why {
    /// The document is not there or not parsed yet.
    Loading,
    /// Requests of the step are open.
    Requests,
    /// The page may still be changing.
    Quiet,
}

impl Why {
    const ALL: [&'static str; 3] = ["settle.loading", "settle.requests", "settle.quiet"];
}

impl Reasons {
    pub fn new() -> Self {
        Self {
            last: Instant::now(),
            spent: Default::default(),
        }
    }

    /// The time since the last call was spent on this.
    pub fn spent(&mut self, why: Why) {
        let now = Instant::now();
        self.spent[why as usize] += now - self.last;
        self.last = now;
    }
}

impl Drop for Reasons {
    fn drop(&mut self) {
        self.spent(Why::Quiet);
        for (what, t) in Why::ALL.into_iter().zip(self.spent) {
            took(what, t);
        }
    }
}
