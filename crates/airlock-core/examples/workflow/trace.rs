//! Collects the engine's timing events and splits the time of a step into them.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde_json::{Value, json};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Default)]
struct Ev(HashMap<&'static str, Value>);

impl Visit for Ev {
    fn record_u64(&mut self, f: &Field, v: u64) {
        self.0.insert(f.name(), v.into());
    }
    fn record_bool(&mut self, f: &Field, v: bool) {
        self.0.insert(f.name(), v.into());
    }
    fn record_str(&mut self, f: &Field, v: &str) {
        self.0.insert(f.name(), v.into());
    }
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        self.record_str(f, &format!("{v:?}"));
    }
}

impl Ev {
    fn str(&self, k: &str) -> &str {
        self.0.get(k).and_then(Value::as_str).unwrap_or_default()
    }
    fn num(&self, k: &str) -> u64 {
        self.0.get(k).and_then(Value::as_u64).unwrap_or_default()
    }
}

static EVENTS: Mutex<Vec<(Instant, Ev)>> = Mutex::new(Vec::new());
static PROBE: AtomicBool = AtomicBool::new(false);

struct Collect;

impl<S: tracing::Subscriber> Layer<S> for Collect {
    fn on_event(&self, e: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut ev = Ev::default();
        e.record(&mut ev);
        EVENTS.lock().unwrap().push((Instant::now(), ev));
    }
    fn enabled(&self, m: &tracing::Metadata<'_>, _: Context<'_, S>) -> bool {
        match m.target() {
            "airlock::timing" => true,
            "airlock::probe" => PROBE.load(Ordering::Relaxed),
            _ => false,
        }
    }
}

/// With `probe`, the page is read all the time, which makes everything a bit slower.
pub fn install(probe: bool) {
    PROBE.store(probe, Ordering::Relaxed);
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

/// What a probed step waited for. Every moment counts once, for the first that applies.
pub const SPLIT: &[&str] = &[
    "document: first byte",
    "document: body",
    "requests that changed the text",
    "requests that changed nothing",
    "no request",
];

/// A request of the tab that the step was about, in ms since the step began.
struct Request {
    id: String,
    from: f64,
    answered: Option<f64>,
    to: f64,
    main: bool,
    waited: bool,
    changed: bool,
    about: Value,
}

/// How long after a request the page may take to show what came.
const LATER: f64 = 150.0;

/// Milliseconds by name, and the requests of the tab that the step was about.
/// `network` is the time in which at least one was open that the step waited for.
pub fn since(start: Instant) -> (BTreeMap<String, f64>, Vec<Value>) {
    let events = std::mem::take(&mut *EVENTS.lock().unwrap());
    let ms = |at: Instant| at.saturating_duration_since(start).as_secs_f64() * 1e3;
    let end = ms(Instant::now());
    let mut out = BTreeMap::new();
    let events: Vec<_> = events.into_iter().filter(|(at, _)| *at >= start).collect();
    // The one it reported on.
    let tab = events.iter().rev().find(|(_, e)| e.str("what") == "tab");
    let tab = tab.map_or(0, |(_, e)| e.num("tab"));
    let mut open: BTreeMap<String, Request> = BTreeMap::new();
    let mut all = Vec::new();
    // When the text became something else: somewhere between the two.
    let (mut texts, mut last): (Vec<(f64, f64)>, _) = (Vec::new(), None);
    for (at, e) in events {
        let (at, id) = (ms(at), e.str("id"));
        match e.str("what") {
            // A redirect goes on under the same id.
            "sent" if e.num("tab") == tab && !open.contains_key(id) => {
                let r = Request {
                    id: id.to_string(),
                    from: at,
                    answered: None,
                    to: end,
                    main: e.str("kind") == "main",
                    waited: e.0.get("waited") == Some(&Value::Bool(true)),
                    changed: false,
                    about: json!({ "kind": e.str("kind"), "method": e.str("method"),
                        "url": e.str("url"), "priority": e.str("priority") }),
                };
                open.insert(id.to_string(), r);
            }
            "answered" => {
                if let Some(r) = open.get_mut(id) {
                    r.answered = Some(at);
                    for k in ["connect", "tls", "server"] {
                        r.about[k] = e.num(k).into();
                    }
                }
            }
            "over" => {
                if let Some(mut r) = open.remove(id) {
                    r.to = at;
                    all.push(r);
                }
            }
            "text" if e.num("tab") == tab => {
                let text = e.num("text");
                if let Some((before, seen)) = last
                    && before != text
                {
                    texts.push((seen, at));
                }
                last = Some((text, at));
            }
            "gave up" => {
                let done = all.iter_mut().find(|r: &&mut Request| r.id == id);
                if let Some(r) = open.get_mut(id).or(done) {
                    r.about["gave up"] = at.into();
                }
            }
            "sent" | "tab" | "text" => {}
            what => {
                *out.entry(what.to_string()).or_insert(0.0) += e.num("us") as f64 / 1e3;
                *out.entry(format!("{what} count")).or_insert(0.0) += 1.0;
            }
        }
    }
    all.extend(open.into_values());
    all.sort_by(|a, b| a.from.total_cmp(&b.from));
    // Of several that could have changed it, each counts as if it did.
    for r in &mut all {
        r.changed = texts.iter().any(|(a, b)| *b > r.to && *a < r.to + LATER);
    }
    if PROBE.load(Ordering::Relaxed) {
        split(&all, end, &mut out);
        out.insert("text complete".into(), texts.last().map_or(0.0, |t| t.1));
    }
    let waited = all.iter().filter(|r| r.waited).map(|r| (r.from, r.to));
    out.insert("network".into(), covered(waited.collect()));
    let show = |r: Request| {
        let mut v = r.about;
        v["from"] = r.from.into();
        v["answered"] = r.answered.into();
        v["to"] = r.to.into();
        v["waited"] = r.waited.into();
        v["changed"] = r.changed.into();
        v
    };
    (out, all.into_iter().map(show).collect())
}

fn split(all: &[Request], end: f64, out: &mut BTreeMap<String, f64>) {
    let mut taken: Vec<(f64, f64)> = Vec::new();
    let mut before = 0.0;
    let mut add = |name: &str, more: Vec<(f64, f64)>| {
        taken.extend(more);
        let now = covered(taken.clone());
        out.insert(name.into(), now - before);
        before = now;
    };
    let main = || all.iter().filter(|r| r.main);
    let waited = |changed: bool| {
        let of = all.iter().filter(move |r| r.waited && !r.main);
        of.filter(move |r| r.changed == changed)
            .map(|r| (r.from, r.to))
            .collect()
    };
    add(
        SPLIT[0],
        main()
            .map(|r| (r.from, r.answered.unwrap_or(r.to)))
            .collect(),
    );
    add(SPLIT[1], main().map(|r| (r.from, r.to)).collect());
    add(SPLIT[2], waited(true));
    add(SPLIT[3], waited(false));
    add(SPLIT[4], vec![(0.0, end)]);
}

/// How much time these cover together.
fn covered(mut spans: Vec<(f64, f64)>) -> f64 {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut sum, mut until) = (0.0, 0.0f64);
    for (from, to) in spans {
        sum += (to - from.max(until)).max(0.0);
        until = until.max(to);
    }
    sum
}
