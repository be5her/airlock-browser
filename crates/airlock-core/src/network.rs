//! Captures the JSON a page fetches, so agents can read data instead of scraping
//! the markup rendered from it.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

pub(crate) type RequestKey = (Arc<str>, String);

/// Responses larger than this are listed but their bodies are not kept.
pub(crate) const MAX_BODY: u64 = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 200;

#[derive(Debug, Clone)]
pub(crate) struct NetEntry {
    pub id: u32,
    pub tab: u32,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub size: u64,
    pub body: Option<Arc<str>>,
    /// Outline of the body, computed once so that listing stays cheap.
    pub shape: String,
}

#[derive(Debug)]
pub(crate) struct PendingRequest {
    pub tab: u32,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub json: bool,
    pub since: Instant,
}

#[derive(Default)]
pub(crate) struct NetLog {
    next: u32,
    entries: VecDeque<NetEntry>,
    pending: HashMap<RequestKey, PendingRequest>,
    total: usize,
}

impl NetLog {
    pub fn started(&mut self, key: RequestKey, req: PendingRequest) {
        if self.pending.len() > 1000 {
            self.pending.clear();
        }
        self.pending.insert(key, req);
    }

    pub fn responded(&mut self, key: &RequestKey, status: u16, mime: &str) {
        if let Some(p) = self.pending.get_mut(key) {
            p.status = status;
            p.json = is_json(mime);
        }
    }

    /// Returns the request when it was a JSON response worth keeping.
    pub fn finished(&mut self, key: &RequestKey) -> Option<PendingRequest> {
        self.pending.remove(key).filter(|p| p.json)
    }

    pub fn is_open(&self, key: &RequestKey) -> bool {
        self.pending.contains_key(key)
    }

    /// Whether a tab waits for data it asked for after `since`. One that takes very long is
    /// rather a page listening for news.
    pub fn fetching(&self, tab: u32, since: Instant) -> bool {
        const NEWS: Duration = Duration::from_secs(5);
        let mut open = self.pending.values().filter(|p| p.tab == tab);
        open.any(|p| p.since >= since && p.since.elapsed() < NEWS)
    }

    pub fn forget(&mut self, key: &RequestKey) {
        self.pending.remove(key);
    }

    pub fn push(&mut self, req: PendingRequest, size: u64, body: Option<(String, String)>) {
        self.next += 1;
        let (body, shape): (Option<Arc<str>>, _) = match body {
            Some((b, s)) => (Some(b.into()), s),
            None => (None, "body not kept".into()),
        };
        self.total += body.as_ref().map_or(0, |b| b.len());
        self.entries.push_back(NetEntry {
            id: self.next,
            tab: req.tab,
            method: req.method,
            url: req.url,
            status: req.status,
            size,
            body,
            shape,
        });
        while self.entries.len() > MAX_ENTRIES || self.total > MAX_TOTAL {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.total -= old.body.map_or(0, |b| b.len());
        }
    }

    pub fn get(&self, id: u32) -> Option<&NetEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn list(&self) -> impl DoubleEndedIterator<Item = &NetEntry> {
        self.entries.iter()
    }
}

fn is_json(mime: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    m.contains("json") && !m.contains("jsonp")
}

/// One-line shape of a JSON document: enough to decide whether to fetch it.
pub(crate) fn shape(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let keys: Vec<_> = m
                .iter()
                .take(12)
                .map(|(k, v)| match v {
                    Value::Array(a) => format!("{k}[{}]", a.len()),
                    Value::Object(_) => format!("{k}{{}}"),
                    _ => k.clone(),
                })
                .collect();
            let more = if m.len() > 12 { ", …" } else { "" };
            format!("{{{}{more}}}", keys.join(", "))
        }
        Value::Array(a) => match a.first() {
            Some(first) => format!("[{}] of {}", a.len(), shape(first)),
            None => "[]".into(),
        },
        Value::String(_) => "string".into(),
        Value::Number(_) => "number".into(),
        Value::Bool(_) => "bool".into(),
        Value::Null => "null".into(),
    }
}

/// Follows a dotted path (`data.items.0.name`). `*` maps over an array.
pub(crate) fn select(v: &Value, path: &str) -> Option<Value> {
    fn go(v: &Value, parts: &[&str]) -> Option<Value> {
        let Some((head, rest)) = parts.split_first() else {
            return Some(v.clone());
        };
        match v {
            Value::Object(m) => go(m.get(*head)?, rest),
            Value::Array(a) if *head == "*" => {
                Some(Value::Array(a.iter().filter_map(|x| go(x, rest)).collect()))
            }
            Value::Array(a) => go(a.get(head.parse::<usize>().ok()?)?, rest),
            _ => None,
        }
    }
    let parts: Vec<&str> = path.split('.').filter(|p| !p.is_empty()).collect();
    go(v, &parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn select_walks_objects_arrays_and_wildcards() {
        let v = json!({"data": {"items": [{"n": 1}, {"n": 2}, {"x": 0}]}});
        assert_eq!(select(&v, "data.items.1.n"), Some(json!(2)));
        assert_eq!(select(&v, "data.items.*.n"), Some(json!([1, 2])));
        assert_eq!(select(&v, "data.nope"), None);
        assert_eq!(select(&v, ""), Some(v.clone()));
    }

    #[test]
    fn log_is_bounded() {
        let mut log = NetLog::default();
        for _ in 0..500 {
            log.push(
                PendingRequest {
                    tab: 1,
                    method: "GET".into(),
                    url: "u".into(),
                    status: 200,
                    json: true,
                    since: Instant::now(),
                },
                0,
                Some(("x".repeat(100_000), String::new())),
            );
        }
        assert!(log.total <= MAX_TOTAL);
        assert_eq!(
            log.total,
            log.list()
                .map(|e| e.body.as_ref().unwrap().len())
                .sum::<usize>()
        );
    }
}
