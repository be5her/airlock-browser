//! Signed-in sessions: moving an account's state between the vault and an in-memory
//! browser context, and keeping that state from going anywhere else.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aho_corasick::{AhoCorasick, MatchKind};
use airlock_vault::{Account, Lease};
use futures_util::future::join_all;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::error::{Code, Error, Result};
use crate::redact::{HIDDEN, looks_like_token};
use crate::session::Session;

const STORAGE: &str = include_str!("storage.js");
/// Sites rotate tokens while in use; losing one to a crash can end the login.
const SAVE_EVERY: Duration = Duration::from_secs(20);
const MAX_ORIGINS: usize = 24;
/// Cookie of a site that cannot exist, present for as long as the jar is intact.
const MARKER: &str = "airlock-marker";

#[derive(Default, Serialize, Deserialize)]
struct StorageState {
    cookies: Vec<Value>,
    origins: BTreeMap<String, OriginState>,
}

#[derive(Default, Serialize, Deserialize)]
struct OriginState {
    local: Vec<(String, String)>,
    session: Vec<(String, String)>,
    idb: Value,
}

#[derive(Deserialize)]
struct Dump {
    origin: String,
    local: Vec<(String, String)>,
    session: Vec<(String, String)>,
    /// Absent from a shallow dump.
    idb: Option<Value>,
}

/// An account in use by a session.
pub(crate) struct Binding {
    lease: Arc<Lease>,
    /// What the vault holds, and a digest of it. Locked for the length of a save.
    stored: tokio::sync::Mutex<(StorageState, u64)>,
    saved_at: Mutex<Instant>,
    /// Origins opened in this session. Their storage may have changed.
    visited: Mutex<BTreeSet<String>>,
    secrets: RwLock<Option<AhoCorasick>>,
}

fn digest(raw: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    raw.hash(&mut h);
    h.finish()
}

/// Runs blocking vault work off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> airlock_vault::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::new(Code::Internal, e.to_string()))?
        .map_err(Into::into)
}

impl Binding {
    /// Reads the account's state. Without any, `None` stands for a first sign-in.
    pub async fn new(lease: Lease) -> Result<Self> {
        let lease = Arc::new(lease);
        let l = lease.clone();
        let raw = blocking(move || l.load()).await?;
        let (state, hash) = match raw {
            Some(raw) => {
                let state = serde_json::from_slice(&raw).map_err(|_| {
                    Error::new(
                        Code::VaultUnavailable,
                        "the account's stored state is unreadable",
                    )
                })?;
                (state, digest(&raw))
            }
            None => (StorageState::default(), 0),
        };
        let b = Self {
            lease,
            secrets: RwLock::new(matcher(&state)),
            stored: tokio::sync::Mutex::new((state, hash)),
            saved_at: Mutex::new(Instant::now()),
            visited: Mutex::default(),
        };
        Ok(b)
    }

    /// Lets others use the account again. Nothing is saved after this.
    pub fn release(&self) {
        self.lease.release();
    }

    pub fn account(&self) -> &Account {
        &self.lease.account
    }

    /// Notes that a page of this address was opened.
    pub fn visited(&self, url: &str) {
        if let Ok(u) = url::Url::parse(url)
            && matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some_and(|h| self.account().covers(h))
        {
            let mut v = self.visited.lock();
            if v.len() < MAX_ORIGINS {
                v.insert(u.origin().ascii_serialization());
            }
        }
    }

    /// Replaces the account's tokens wherever they show up in `text`.
    pub fn scrub(&self, text: String) -> String {
        let secrets = self.secrets.read();
        let Some(ac) = secrets.as_ref() else {
            return text;
        };
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for m in ac.find_iter(&text) {
            if m.start() < at {
                continue;
            }
            out.push_str(&text[at..m.start()]);
            out.push_str(HIDDEN);
            // Only the start of a secret is matched, since long values are shown
            // shortened. Take the rest of it along.
            let rest = &text.as_bytes()[m.end()..];
            let tail = rest
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || b"-_.~+/=%".contains(b))
                .count();
            at = m.end() + tail;
        }
        out.push_str(&text[at..]);
        out
    }
}

/// How much of a secret identifies it.
const PREFIX: usize = 20;

fn matcher(state: &StorageState) -> Option<AhoCorasick> {
    let mut found = BTreeSet::new();
    let mut add = |v: &str, http_only: bool| {
        let decoded = percent_decode(v);
        for v in [v, decoded.as_str()] {
            let v = v.trim_matches('"');
            // A long cookie that scripts may not read is a credential, unless it is
            // plainly the user's address.
            let hidden = http_only && v.len() >= 24 && !v.contains(['@', ' ']);
            if looks_like_token(v) || hidden {
                let end = v.char_indices().nth(PREFIX).map_or(v.len(), |(i, _)| i);
                found.insert(v[..end].to_string());
            }
        }
    };
    for c in &state.cookies {
        add(
            c["value"].as_str().unwrap_or_default(),
            c["httpOnly"] == true,
        );
    }
    for o in state.origins.values() {
        for (_, v) in o.local.iter().chain(&o.session) {
            match serde_json::from_str::<Value>(v) {
                Ok(j @ (Value::Object(_) | Value::Array(_))) => {
                    leaves(&j, &mut |s| add(s, false));
                }
                _ => add(v, false),
            }
        }
        leaves(&o.idb, &mut |s| add(s, false));
    }
    if found.is_empty() {
        return None;
    }
    AhoCorasick::builder()
        .match_kind(MatchKind::LeftmostLongest)
        .build(found.iter().take(5000))
        .ok()
}

fn leaves(v: &Value, f: &mut impl FnMut(&str)) {
    match v {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter().for_each(|v| leaves(v, f)),
        Value::Object(o) => o.values().for_each(|v| leaves(v, f)),
        _ => {}
    }
}

fn percent_decode(s: &str) -> String {
    // The query parser does exactly this once `+` is out of its way.
    url::form_urlencoded::parse(s.replace('+', "%2B").as_bytes())
        .next()
        .map_or_else(String::new, |(k, _)| k.into_owned())
}

/// Turns a cookie as Chrome reports it into one Chrome accepts.
fn restorable(c: &Value) -> Value {
    let mut out = json!({});
    for k in [
        "name",
        "value",
        "path",
        "secure",
        "httpOnly",
        "sameSite",
        "priority",
        "sourceScheme",
        "sourcePort",
        "partitionKey",
    ] {
        if !c[k].is_null() {
            out[k] = c[k].clone();
        }
    }
    if c["session"] != true {
        out["expires"] = c["expires"].clone();
    }
    let domain = c["domain"].as_str().unwrap_or_default();
    if domain.starts_with('.') {
        out["domain"] = domain.into();
    } else {
        // Naming a domain would widen a host-only cookie to its subdomains.
        let secure = c["secure"] == true || c["sourceScheme"] == "Secure";
        let scheme = if secure { "https" } else { "http" };
        let path = c["path"].as_str().unwrap_or("/");
        out["url"] = format!("{scheme}://{domain}{path}").into();
    }
    out
}

impl Session {
    /// Loads the account's state into this session's empty browser context.
    pub(crate) async fn restore_account(self: &Arc<Self>) -> Result<()> {
        let Some(b) = self.account.get() else {
            return Ok(());
        };
        let stored = b.stored.lock().await;
        let state = &stored.0;
        self.restore_cookies(state).await?;
        let origins: Vec<_> = state
            .origins
            .iter()
            .filter(|(_, o)| {
                !o.local.is_empty()
                    || !o.session.is_empty()
                    || o.idb.as_array().is_some_and(|a| !a.is_empty())
            })
            .collect();
        if origins.is_empty() {
            return Ok(());
        }
        // Session storage belongs to a tab, so this has to happen in the agent's own.
        let tab = self.active_tab()?;
        let sid = self.tab_sid(tab)?;
        self.set_blank(&sid, true);
        for (origin, o) in origins {
            let expr = format!("({STORAGE}).load({}, {})", json!(origin), json!(o));
            if let Err(e) = self.on_blank_page(&sid, origin, &expr).await {
                tracing::warn!("storage of {origin} could not be restored: {e}");
            }
        }
        self.set_blank(&sid, false);
        self.apply_resource_rules(&sid);
        // The blank pages are not somewhere to go back to.
        self.cdp
            .send(Some(&sid), "Page.resetNavigationHistory", json!({}));
        Ok(())
    }

    async fn restore_cookies(&self, state: &StorageState) -> Result<()> {
        let set = |cookies: Vec<Value>| {
            self.cdp.call(
                None,
                "Storage.setCookies",
                json!({ "cookies": cookies, "browserContextId": self.context_id }),
            )
        };
        let cookies: Vec<_> = state.cookies.iter().map(restorable).collect();
        if !cookies.is_empty() && set(cookies.clone()).await.is_err() {
            // One bad cookie fails the whole batch.
            for r in join_all(cookies.into_iter().map(|c| set(vec![c]))).await {
                if let Err(e) = r {
                    tracing::warn!("a cookie could not be restored: {e}");
                }
            }
        }
        // Last, so that its presence means the others were there too.
        set(vec![json!({
            "name": MARKER, "value": "1", "url": format!("https://{MARKER}.invalid/"), "secure": true,
        })])
        .await?;
        Ok(())
    }

    /// Saves in the background if the last save is getting old.
    pub(crate) fn save_account_soon(self: &Arc<Self>) {
        let Some(b) = self.account.get() else { return };
        {
            let mut at = b.saved_at.lock();
            if at.elapsed() < SAVE_EVERY {
                return;
            }
            *at = Instant::now();
        }
        let this = self.clone();
        tokio::spawn(async move {
            if let Err(e) = this.save_account(false).await {
                tracing::warn!("account state was not saved: {e}");
            }
        });
    }

    /// Writes the account's current state to the vault. `last` also collects what
    /// is slow to read; use it when the session is about to end.
    pub async fn save_account(self: &Arc<Self>, last: bool) -> Result<()> {
        let Some(b) = self.account.get() else {
            return Ok(());
        };
        let mut stored = b.stored.lock().await;
        let mut r = self
            .cdp
            .call(
                None,
                "Storage.getCookies",
                json!({ "browserContextId": self.context_id }),
            )
            .await?;
        let mut cookies = match r["cookies"].take() {
            Value::Array(a) => a,
            _ => return Err(Error::new(Code::Internal, "no cookies in reply")),
        };
        // When Chrome's network process dies, a new one starts with an empty jar.
        // Saving that would overwrite a good login; put the login back instead.
        if !cookies.iter().any(|c| c["name"] == MARKER) {
            tracing::warn!("the browser lost its cookies; restoring those of the last save");
            return self.restore_cookies(&stored.0).await;
        }
        // Only the account's own sites: a sign-in through another provider must not
        // quietly store that provider's login as well.
        cookies.retain(|c| {
            let domain = c["domain"].as_str().unwrap_or_default();
            b.account().covers(domain.trim_start_matches('.'))
        });
        stored.0.cookies = cookies;

        let mains: Vec<_> = {
            let st = self.state.lock();
            let live = st.tabs.iter().filter(|(_, t)| !t.crashed && !t.hung);
            live.map(|(id, t)| (*id, t.main_frame.clone())).collect()
        };
        let expr = format!("({STORAGE}).dump({last})");
        let dumps = join_all(
            mains
                .iter()
                .map(|(tab, frame)| self.page_eval(*tab, frame, &expr)),
        )
        .await;
        let mut seen = BTreeSet::new();
        for d in dumps.into_iter().flatten() {
            seen.extend(merge(&mut stored.0, b.account(), &d));
        }
        if last {
            let rest: Vec<String> = b.visited.lock().difference(&seen).cloned().collect();
            if !rest.is_empty() {
                for d in self.dump_unseen(&rest, &expr).await? {
                    merge(&mut stored.0, b.account(), &d);
                }
            }
        }

        *b.secrets.write() = matcher(&stored.0);
        let raw = Zeroizing::new(serde_json::to_vec(&stored.0).unwrap_or_default());
        let hash = digest(&raw);
        if hash != stored.1 {
            let lease = b.lease.clone();
            blocking(move || lease.store(&raw)).await?;
            stored.1 = hash;
        }
        *b.saved_at.lock() = Instant::now();
        Ok(())
    }

    /// Reads the storage of origins that have no open page, through a hidden one.
    async fn dump_unseen(&self, origins: &[String], expr: &str) -> Result<Vec<Value>> {
        let (target, sid) = self.open_helper().await?;
        let mut out = Vec::new();
        for o in origins {
            match self.on_blank_page(&sid, o, expr).await {
                Ok(v) => out.push(v),
                Err(e) => tracing::warn!("storage of {o} could not be read: {e}"),
            }
        }
        self.set_blank(&sid, false);
        self.cdp
            .send(None, "Target.closeTarget", json!({ "targetId": target }));
        Ok(out)
    }

    /// Evaluates `expr` in an empty document of `origin`. Nothing is requested from
    /// the network and none of the site's code runs.
    async fn on_blank_page(&self, sid: &str, origin: &str, expr: &str) -> Result<Value> {
        let limit = Duration::from_secs(10);
        let call = |m: &str, p: Value| self.cdp.call_with_timeout(Some(sid), m, p, limit);
        let nav = call("Page.navigate", json!({ "url": format!("{origin}/") })).await?;
        if let Some(e) = nav["errorText"].as_str() {
            return Err(Error::new(Code::Internal, e.to_string()));
        }
        let mut r = call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }),
        )
        .await?;
        if r["exceptionDetails"].is_object() {
            return Err(Error::new(Code::Internal, "storage script failed"));
        }
        Ok(r["result"]["value"].take())
    }

    /// Hides the account's credentials in text meant for the agent.
    pub(crate) fn scrub(&self, text: String) -> String {
        match self.account.get() {
            Some(b) => b.scrub(text),
            None => text,
        }
    }
}

/// Takes over a dump and returns its origin, if the account covers it.
fn merge(state: &mut StorageState, account: &Account, dump: &Value) -> Option<String> {
    let d: Dump = serde_json::from_str(dump.as_str()?).ok()?;
    let host = url::Url::parse(&d.origin).ok()?.host_str()?.to_string();
    if !account.covers(&host) {
        return None;
    }
    let o = state.origins.entry(d.origin.clone()).or_default();
    o.local = d.local;
    // A blank page has no session storage; that says nothing about the tabs before it.
    if !d.session.is_empty() {
        o.session = d.session;
    }
    if let Some(idb) = d.idb {
        o.idb = idb;
    }
    Some(d.origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_keep_their_scope() {
        let host_only = restorable(&json!({
            "name": "__Host-s", "value": "v", "domain": "a.b", "path": "/", "secure": true,
            "session": true, "expires": -1, "size": 9, "sameSite": "Lax",
        }));
        assert_eq!(
            host_only,
            json!({ "name": "__Host-s", "value": "v", "path": "/", "secure": true,
                    "sameSite": "Lax", "url": "https://a.b/" })
        );
        let wide = restorable(&json!({
            "name": "d", "value": "v", "domain": ".a.b", "path": "/x", "secure": false,
            "session": false, "expires": 1.5,
        }));
        assert_eq!(wide["domain"], ".a.b");
        assert_eq!(wide["expires"], 1.5);
        assert!(wide["url"].is_null());
    }

    #[test]
    fn secrets_are_found_shortened_encoded_and_nested() {
        let token = "ghs_16C7e42F292c6912E7710c838347Ae178B4a";
        let mut origins = BTreeMap::new();
        origins.insert(
            "https://a.b".to_string(),
            OriginState {
                local: vec![(
                    "auth".into(),
                    json!({ "user": "ada", "t": token }).to_string(),
                )],
                ..Default::default()
            },
        );
        let state = StorageState {
            cookies: vec![
                json!({ "value": "%22eyJhbGciOiJI.eyJzdWIiOiIx.SflKxwRJSMeK%22", "httpOnly": true }),
                json!({ "value": "ada.lovelace@example.com", "httpOnly": true }),
                json!({ "value": "dark", "httpOnly": false }),
            ],
            origins,
        };
        let ac = matcher(&state).unwrap();
        let hits = |t: &str| ac.find_iter(t).count();
        assert_eq!(hits(token), 1);
        assert_eq!(hits(&token[..30]), 1);
        assert_eq!(hits("x eyJhbGciOiJI.eyJzdWIiOiIx.Sfl… y"), 1);
        assert_eq!(hits("ada ada.lovelace@example.com dark"), 0);
    }
}
