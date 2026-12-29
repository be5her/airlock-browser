//! Collects the engine's timing events and splits the time of a step into them.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Default, Clone)]
struct Ev {
    what: String,
    us: u64,
    id: String,
    open: bool,
    url: String,
}

impl Visit for Ev {
    fn record_u64(&mut self, f: &Field, v: u64) {
        if f.name() == "us" {
            self.us = v;
        }
    }
    fn record_bool(&mut self, _: &Field, v: bool) {
        self.open = v;
    }
    fn record_str(&mut self, f: &Field, v: &str) {
        match f.name() {
            "what" => self.what = v.into(),
            "id" => self.id = v.into(),
            _ => self.url = v.into(),
        }
    }
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.record_str(f, &format!("{v:?}"));
    }
}

static EVENTS: Mutex<Vec<(Instant, Ev)>> = Mutex::new(Vec::new());

struct Collect;

impl<S: tracing::Subscriber> Layer<S> for Collect {
    fn on_event(&self, e: &tracing::Event<'_>, _: Context<'_, S>) {
        if e.metadata().target() == "airlock::timing" {
            let mut ev = Ev::default();
            e.record(&mut ev);
            EVENTS.lock().unwrap().push((Instant::now(), ev));
        }
    }
    fn enabled(&self, m: &tracing::Metadata<'_>, _: Context<'_, S>) -> bool {
        m.target() == "airlock::timing"
    }
}

pub fn install() {
    tracing_subscriber::registry().with(Collect).init();
}

/// These follow one another and add up to the step; the rest happens next to them.
pub const PARTS: &[&str] = &[
    "navigate",
    "settle.loading",
    "settle.requests",
    "settle.follow",
    "settle.quiet",
    "locate",
    "input",
    "snapshot",
    "diff",
    "redact+history",
];

/// Milliseconds by name. `network` is the time in which at least one request that the
/// step had started was open. Also returns the slowest requests.
pub fn since(start: Instant) -> (BTreeMap<String, f64>, Vec<(f64, String)>) {
    let events = std::mem::take(&mut *EVENTS.lock().unwrap());
    let end = Instant::now();
    let mut out = BTreeMap::new();
    let mut open: BTreeMap<String, (Instant, String)> = BTreeMap::new();
    let mut spans = Vec::new();
    for (at, e) in events.into_iter().filter(|(at, _)| *at >= start) {
        match e.what.as_str() {
            "request" if e.open => {
                // A redirect goes on under the same id.
                open.entry(e.id).or_insert((at, e.url));
            }
            "request" => {
                if let Some((from, url)) = open.remove(&e.id) {
                    spans.push((from, at, url));
                }
            }
            what => {
                *out.entry(what.to_string()).or_insert(0.0) += e.us as f64 / 1e3;
                *out.entry(format!("{what} count")).or_insert(0.0) += 1.0;
            }
        }
    }
    spans.extend(open.into_values().map(|(from, url)| (from, end, url)));
    spans.sort_by_key(|s| s.0);
    let (mut busy, mut until) = (0.0, start);
    let mut slow: Vec<_> = Vec::new();
    for (from, to, url) in spans {
        slow.push(((to - from).as_secs_f64() * 1e3, url));
        if to > until {
            busy += (to - from.max(until)).as_secs_f64() * 1e3;
            until = to;
        }
    }
    out.insert("network".into(), busy);
    slow.sort_by(|a, b| b.0.total_cmp(&a.0));
    (out, slow)
}
