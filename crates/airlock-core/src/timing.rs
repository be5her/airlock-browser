//! Where the time of a step goes, for `examples/workflow.rs`. Without a subscriber that
//! asks for this target the events cost next to nothing.

use std::time::{Duration, Instant};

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

/// A request that a page needs was sent, or is over.
pub(crate) fn request(id: &str, open: bool, url: &str) {
    tracing::trace!(target: TARGET, what = "request", id, open, url);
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
    /// One has just ended and might lead to another.
    Follow,
    /// The page may still be changing.
    Quiet,
}

impl Why {
    const ALL: [&'static str; 4] = [
        "settle.loading",
        "settle.requests",
        "settle.follow",
        "settle.quiet",
    ];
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
