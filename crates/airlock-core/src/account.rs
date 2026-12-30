//! Signed-in sessions: moving an account's state between the vault and an in-memory
//! browser context, and keeping that state from going anywhere else.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use airlock_vault::{Account, Guard, Lease, Login};
use futures_util::future::join_all;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::OwnedMutexGuard;
use zeroize::Zeroizing;

use crate::action::{ObserveOptions, Step};
use crate::error::{Code, Error, Result};
use crate::history::Event;
use crate::redact;
use crate::relogin::Attempts;
use crate::secrets::{CUT, Secrets, each_text};
use crate::session::Session;
use crate::snapshot::clip;

const STORAGE: &str = include_str!("storage.js");
/// Sites rotate tokens while in use; losing one to a crash can end the login.
const SAVE_EVERY: Duration = Duration::from_secs(20);
const MAX_ORIGINS: usize = 24;
/// Cookie of a site that cannot exist, present for as long as the jar is intact.
const MARKER: &str = "airlock-marker";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct StorageState {
    cookies: Vec<Value>,
    origins: BTreeMap<String, OriginState>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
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

/// What the vault holds, and a digest of it.
type Stored = (StorageState, u64);

/// What could not be put into the browser. It must not be missed when saving.
#[derive(Default)]
struct Unrestored {
    cookies: Vec<Value>,
    origins: BTreeSet<String>,
}

/// An account in use by a session.
pub(crate) struct Binding {
    pub lease: Arc<Lease>,
    /// A copy to look around with. It cannot change anything, and is never saved.
    pub snapshot: bool,
    /// Host a login is stored for. It can be added while the account is open.
    login: Mutex<Option<String>>,
    pub attempts: Arc<Attempts>,
    /// Pages that look like they ask for a login and do not mean this account's.
    pub not_logins: Mutex<BTreeSet<String>>,
    /// The mode can change while the account is open.
    guard: Mutex<Guard>,
    /// Nothing is written while this is set, since the user may still cancel.
    draft: AtomicBool,
    /// Locked for the length of a save.
    stored: Arc<tokio::sync::Mutex<Stored>>,
    unrestored: Mutex<Unrestored>,
    saved_at: Mutex<Instant>,
    /// Origins opened in this session. Their storage may have changed.
    visited: Mutex<BTreeSet<String>>,
    secrets: RwLock<Secrets>,
    /// Digest of what `secrets` was last taught.
    taught: Mutex<u64>,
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
    /// Reads the account's state. `interactive` says that the user is about to sign
    /// in, which also mends an account whose state is lost.
    pub async fn new(lease: Lease, interactive: bool, attempts: Arc<Attempts>) -> Result<Self> {
        let lease = Arc::new(lease);
        let l = lease.clone();
        // Reading it and picking out the credentials takes a while when there is much.
        let (stored, secrets) = blocking(move || {
            let raw = match l.load() {
                Err(e) if !interactive => return Err(e),
                raw => raw.unwrap_or_default(),
            };
            let state = raw
                .as_ref()
                .map(|r| serde_json::from_slice::<StorageState>(r));
            let mut state = match state {
                Some(Ok(s)) => s,
                None | Some(Err(_)) if interactive => StorageState::default(),
                None => return Ok(None),
                Some(Err(_)) => {
                    let what = format!("the stored state of account {:?}", l.account.alias);
                    return Err(airlock_vault::Error::Damaged(what));
                }
            };
            // The sites may have changed since.
            state.origins.retain(|o, _| covers_origin(&l.account, o));
            let secrets = credentials(&state);
            let hash = raw.map_or(0, |r| digest(&r));
            Ok(Some(((state, hash), secrets)))
        })
        .await?
        .ok_or_else(|| not_signed_in(&lease.account.alias))?;
        Ok(Self::with(lease, false, stored, secrets, attempts))
    }

    /// A copy of an account's state: the one given, or else the one last saved.
    pub async fn snapshot(
        lease: Lease,
        state: Option<StorageState>,
        attempts: Arc<Attempts>,
    ) -> Result<Self> {
        let Some(state) = state else {
            let b = Self::new(lease, false, attempts).await?;
            return Ok(Self {
                snapshot: true,
                ..b
            });
        };
        let (state, secrets) = blocking(move || {
            let secrets = credentials(&state);
            Ok((state, secrets))
        })
        .await?;
        Ok(Self::with(
            Arc::new(lease),
            true,
            (state, 0),
            secrets,
            attempts,
        ))
    }

    fn with(
        lease: Arc<Lease>,
        snapshot: bool,
        stored: Stored,
        secrets: Secrets,
        attempts: Arc<Attempts>,
    ) -> Self {
        Self {
            snapshot,
            login: Mutex::new(lease.account.login.clone()),
            attempts,
            not_logins: Mutex::default(),
            guard: Mutex::new(lease.account.guard),
            draft: AtomicBool::new(false),
            lease,
            secrets: RwLock::new(secrets),
            taught: Mutex::new(0),
            stored: Arc::new(tokio::sync::Mutex::new(stored)),
            unrestored: Mutex::default(),
            saved_at: Mutex::new(Instant::now()),
            visited: Mutex::default(),
        }
    }

    /// What was last read from the browser.
    pub async fn state(&self) -> StorageState {
        self.stored.lock().await.0.clone()
    }

    pub fn has_login(&self) -> bool {
        self.login.lock().is_some()
    }

    pub fn login_host(&self) -> Option<String> {
        self.login.lock().clone()
    }

    pub fn set_login_host(&self, host: Option<String>) {
        *self.login.lock() = host;
    }

    /// Hides a stored login from whatever is said about this session.
    pub fn hide_login(&self, l: &Login) {
        let mut s = self.secrets.write();
        s.hide(&l.password);
        for t in l.totp.iter().flat_map(|t| crate::totp::spellings(t)) {
            s.hide(&t);
        }
    }

    pub fn gives_away(&self, text: &str) -> bool {
        self.secrets.read().gives_away(text)
    }

    /// Hides the stored login before anything is said. Pages may show a password that
    /// was not entered in this session.
    pub async fn hide_stored_login(&self) {
        if self.has_login() {
            let l = self.lease.clone();
            if let Ok(Some(l)) = blocking(move || l.login()).await {
                self.hide_login(&l);
            }
        }
    }

    /// Lets others use the account again. Nothing is saved after this.
    pub fn release(&self) {
        self.lease.release();
    }

    pub fn guard(&self) -> Guard {
        if self.snapshot {
            return Guard::ReadOnly;
        }
        *self.guard.lock()
    }

    pub fn set_guard(&self, guard: Guard) {
        *self.guard.lock() = guard;
    }

    /// Keeps what is saved in memory until this is called again with `false`.
    pub fn set_draft(&self, on: bool) {
        self.draft.store(on, Ordering::SeqCst);
    }

    /// Writes down what was saved so far, when the browser has nothing more to add.
    pub async fn commit(&self) -> Result<()> {
        self.set_draft(false);
        let stored = self.stored.clone().lock_owned().await;
        write(self, stored).await.map(drop)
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

    pub fn scrub(&self, text: String) -> String {
        self.secrets.read().scrub(text)
    }

    pub fn scrub_all(&self, text: String) -> String {
        self.secrets.read().scrub_all(text)
    }

    pub fn finish_cuts(&self, text: String) -> String {
        self.secrets.read().finish_cuts(text)
    }

    pub fn shows(&self, hit: [&str; 3]) -> bool {
        self.secrets.read().shows(hit)
    }

    pub fn spare(&self) -> usize {
        self.secrets.read().spare()
    }

    pub fn heard(&self, text: &str) -> bool {
        self.secrets.write().heard(text)
    }

    /// What a page has to look for to keep credentials out of a picture.
    pub fn secret_prefixes(&self) -> Value {
        let s = self.secrets.read();
        json!(s.prefixes().into_iter().take(2000).collect::<Vec<_>>())
    }

    fn covered(&self, mut cookies: Vec<Value>) -> Vec<Value> {
        cookies.retain(|c| {
            let domain = c["domain"].as_str().unwrap_or_default();
            self.account().covers_cookie(domain)
        });
        cookies
    }
}

fn credentials(state: &StorageState) -> Secrets {
    let mut secrets = Secrets::default();
    let areas = state.origins.values();
    secrets.learn(
        &state.cookies,
        entries(areas.flat_map(|o| o.local.iter().chain(&o.session))),
        state.origins.values().map(|o| &o.idb),
    );
    secrets
}

fn entries<'a>(
    pairs: impl Iterator<Item = &'a (String, String)>,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    pairs.map(|(k, v)| (k.as_str(), v.as_str()))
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
        b.unrestored.lock().cookies = self.restore_cookies(state).await?;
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
            match self.on_blank_page(&sid, origin, &expr).await {
                Ok(Value::Bool(true)) => {}
                r => {
                    tracing::warn!("storage of {origin} could not be restored: {r:?}");
                    b.unrestored.lock().origins.insert(origin.clone());
                }
            }
        }
        // The blank pages are not somewhere to go back to.
        let _ = self
            .cdp
            .call(Some(&sid), "Page.navigate", json!({ "url": "about:blank" }))
            .await;
        self.set_blank(&sid, false);
        self.apply_resource_rules(&sid);
        self.cdp
            .send(Some(&sid), "Page.resetNavigationHistory", json!({}));
        Ok(())
    }

    /// Returns the cookies the browser would not take.
    async fn restore_cookies(&self, state: &StorageState) -> Result<Vec<Value>> {
        let set = |cookies: Vec<Value>| {
            self.cdp.call(
                None,
                "Storage.setCookies",
                json!({ "cookies": cookies, "browserContextId": self.context_id }),
            )
        };
        let cookies: Vec<_> = state.cookies.iter().map(restorable).collect();
        let mut refused = Vec::new();
        if !cookies.is_empty() && set(cookies.clone()).await.is_err() {
            // One bad cookie fails the whole batch.
            let each = join_all(cookies.into_iter().map(|c| set(vec![c]))).await;
            for (r, c) in each.into_iter().zip(&state.cookies) {
                if let Err(e) = r {
                    tracing::warn!("a cookie could not be restored: {e}");
                    refused.push(c.clone());
                }
            }
        }
        // Last, so that its presence means the others were there too.
        set(vec![json!({
            "name": MARKER, "value": "1", "url": format!("https://{MARKER}.invalid/"), "secure": true,
        })])
        .await?;
        Ok(refused)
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
        let Some(b) = self.account.get().filter(|b| !b.snapshot) else {
            return Ok(());
        };
        let mut stored = b.stored.clone().lock_owned().await;
        let cookies = self.cookies().await?;
        // When Chrome's network process dies, a new one starts with an empty jar.
        // Saving that would overwrite a good login; put the login back instead.
        let marker = format!("{MARKER}.invalid");
        let intact = |c: &Value| c["name"] == MARKER && c["domain"] == marker.as_str();
        if cookies.iter().any(intact) {
            // Only the account's own sites: a sign-in through another provider must
            // not quietly store that provider's login as well.
            let mut cookies = b.covered(cookies);
            let same =
                |a: &Value, b: &Value| ["name", "domain", "path"].iter().all(|k| a[*k] == b[*k]);
            for c in &b.unrestored.lock().cookies {
                if !cookies.iter().any(|x| same(x, c)) {
                    cookies.push(c.clone());
                }
            }
            stored.0.cookies = cookies;
        } else {
            tracing::warn!("the browser lost its cookies; restoring those of the last save");
            let refused = self.restore_cookies(&stored.0).await?;
            b.unrestored.lock().cookies = refused;
        }
        let mut seen = self.collect(&mut stored.0, false).await;
        // What is quick to read is safe before the slow part begins.
        stored = write(b, stored).await?;
        if last {
            seen.extend(self.collect(&mut stored.0, true).await);
            let rest: Vec<String> = b.visited.lock().difference(&seen).cloned().collect();
            if !rest.is_empty() {
                for (d, own_tab) in self.dump_unseen(&rest).await? {
                    b.merge(&mut stored.0, &d, own_tab, self.interactive);
                }
            }
            write(b, stored).await?;
        }
        *b.saved_at.lock() = Instant::now();
        Ok(())
    }

    /// Takes over the storage of all open pages and returns their origins.
    async fn collect(&self, state: &mut StorageState, deep: bool) -> BTreeSet<String> {
        let Some(b) = self.account.get() else {
            return BTreeSet::new();
        };
        let mains: Vec<_> = {
            let st = self.state.lock();
            let live = st.tabs.iter().filter(|(_, t)| !t.crashed && !t.hung);
            live.map(|(id, t)| (*id, t.main_frame.clone())).collect()
        };
        let expr = format!("({STORAGE}).dump({deep})");
        let dumps = mains
            .iter()
            .map(|(tab, frame)| self.page_eval(*tab, frame, &expr));
        join_all(dumps)
            .await
            .into_iter()
            .flatten()
            .filter_map(|d| b.merge(state, &d, true, self.interactive))
            .collect()
    }

    /// Whether the last save found nothing at all on the account's sites.
    pub async fn account_is_empty(&self) -> bool {
        match self.account.get() {
            Some(b) => {
                let s = b.stored.lock().await;
                let used = |o: &OriginState| {
                    !o.local.is_empty() || o.idb.as_array().is_some_and(|a| !a.is_empty())
                };
                s.0.cookies.is_empty() && !s.0.origins.values().any(used)
            }
            None => true,
        }
    }

    async fn cookies(&self) -> Result<Vec<Value>> {
        let p = json!({ "browserContextId": self.context_id });
        let mut r = self.cdp.call(None, "Storage.getCookies", p).await?;
        match r["cookies"].take() {
            Value::Array(a) => Ok(a),
            _ => Err(Error::new(Code::Internal, "no cookies in reply")),
        }
    }

    /// Learns credentials the site has just issued, before anything it says about
    /// them is passed on.
    pub(crate) async fn refresh_secrets(&self) {
        let Some(b) = self.account.get() else { return };
        let mains: Vec<_> = {
            let st = self.state.lock();
            let live = st.tabs.iter().filter(|(_, t)| !t.crashed && !t.hung);
            live.map(|(id, t)| (*id, t.main_frame.clone())).collect()
        };
        let expr = format!("({STORAGE}).dump(false)");
        let dumps = mains.iter().map(async |(tab, frame)| {
            let v = self.page_eval(*tab, frame, &expr).await.ok()?;
            serde_json::from_str::<Dump>(v.as_str()?).ok()
        });
        let (cookies, dumps) = tokio::join!(self.cookies(), join_all(dumps));
        let cookies = b.covered(cookies.unwrap_or_default());
        let pairs = dumps
            .iter()
            .flatten()
            .flat_map(|d| d.local.iter().chain(&d.session))
            // Caches, not credentials, and slow to search.
            .filter(|(_, v)| v.len() <= 64 * 1024);
        let mut h = DefaultHasher::new();
        for c in &cookies {
            c["value"].as_str().hash(&mut h);
        }
        pairs.clone().for_each(|p| p.hash(&mut h));
        let now = h.finish();
        if std::mem::replace(&mut *b.taught.lock(), now) != now {
            b.secrets.write().learn(&cookies, entries(pairs), [].iter());
        }
    }

    /// Reads the storage of origins that have no open page. The agent's own tab is
    /// used when there is one, since only that tab has its session storage.
    async fn dump_unseen(&self, origins: &[String]) -> Result<Vec<(Value, bool)>> {
        let expr = format!("({STORAGE}).dump(true)");
        let own = {
            let st = self.state.lock();
            let t = st.tabs.get(&st.home());
            t.filter(|t| !t.crashed && !t.hung && !self.interactive)
                .map(|t| t.sid.clone())
        };
        let (target, sid) = match own {
            Some(sid) => {
                self.set_blank(&sid, true);
                (None, sid)
            }
            None => {
                let (target, sid) = self.open_helper().await?;
                (Some(target), sid)
            }
        };
        let mut out = Vec::new();
        for o in origins {
            match self.on_blank_page(&sid, o, &expr).await {
                Ok(v) => out.push((v, target.is_none())),
                Err(e) => tracing::warn!("storage of {o} could not be read: {e}"),
            }
        }
        self.set_blank(&sid, false);
        if let Some(t) = target {
            self.cdp
                .send(None, "Target.closeTarget", json!({ "targetId": t }));
        }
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
        // The document may still be changing hands when the navigation is reported.
        let guarded = format!("location.origin === {} ? {expr} : null", json!(origin));
        for _ in 0..20 {
            let r = call(
                "Runtime.evaluate",
                json!({ "expression": guarded, "returnByValue": true, "awaitPromise": true }),
            )
            .await;
            match r {
                Err(e) if e.is_context_lost() => {}
                Err(e) => return Err(e.into()),
                Ok(r) if r["exceptionDetails"].is_object() => {
                    return Err(Error::new(Code::Internal, "storage script failed"));
                }
                Ok(mut r) if !r["result"]["value"].is_null() => {
                    return Ok(r["result"]["value"].take());
                }
                Ok(_) => {}
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Err(Error::new(Code::Timeout, "the blank page did not load"))
    }

    /// Hides the account's credentials in text meant for the agent.
    pub(crate) fn scrub(&self, text: String) -> String {
        match self.account.get() {
            Some(b) => b.scrub(text),
            None => text,
        }
    }

    /// The same for what is kept.
    pub(crate) fn scrub_all(&self, text: String) -> String {
        match self.account.get() {
            Some(b) => b.scrub_all(text),
            None => text,
        }
    }

    /// Shortens a text after hiding the credentials in it: half of one could not be recognized
    /// any more.
    pub(crate) fn clip(&self, text: &str, max: usize) -> String {
        clip(&self.scrub(text.into()), max)
    }

    /// An address for the agent.
    pub(crate) fn url(&self, raw: &str, max: usize) -> String {
        self.clip(&redact::whole_url(raw), max)
    }

    /// Finishes what inject.js has cut. It adds what follows a cut, so that a credential which
    /// is cut in two can be told.
    pub(crate) async fn finish_cuts(&self, v: &mut Value) {
        fn any(v: &Value) -> bool {
            match v {
                Value::String(s) => s.contains(CUT),
                Value::Array(a) => a.iter().any(any),
                Value::Object(o) => o.values().any(any),
                _ => false,
            }
        }
        if let Some(b) = self.account.get()
            && any(v)
        {
            self.refresh_secrets().await;
            each_text(v, &|s| b.finish_cuts(s));
        }
    }

    /// To be told of everything the agent enters. A password that the agent wrote is
    /// not hidden from it, since that would tell it that the guess was right.
    pub(crate) fn heard(&self, text: &str) {
        if self.account.get().is_some_and(|b| b.heard(text)) {
            self.log(Event::Passed {
                kind: None,
                what: "something with the stored password in it".into(),
                why: "the agent wrote it by itself, so it may know the password".into(),
            });
        }
    }

    pub(crate) fn heard_steps(&self, steps: &[Step]) {
        for s in steps {
            // Single letters add up to words.
            let key = s.key.as_deref().filter(|k| k.chars().count() == 1);
            let texts = s.values.iter().flatten().map(String::as_str);
            for t in [s.text.as_deref(), s.url.as_deref(), s.name.as_deref(), key]
                .into_iter()
                .flatten()
                .chain(texts)
            {
                self.heard(t);
            }
        }
    }

    pub(crate) fn heard_look(&self, o: &ObserveOptions) {
        for t in [&o.find, &o.path].into_iter().flatten() {
            self.heard(t);
        }
    }
}

/// Writes the state if it changed. Holding the lock throughout, on its own thread:
/// being cancelled must not leave the state half taken.
async fn write(
    b: &Binding,
    mut stored: OwnedMutexGuard<Stored>,
) -> Result<OwnedMutexGuard<Stored>> {
    if b.draft.load(Ordering::SeqCst) {
        return Ok(stored);
    }
    let lease = b.lease.clone();
    blocking(move || {
        let raw = Zeroizing::new(serde_json::to_vec(&stored.0).unwrap_or_default());
        let hash = digest(&raw);
        if hash != stored.1 {
            lease.store(&raw)?;
            stored.1 = hash;
        }
        Ok(stored)
    })
    .await
}

pub(crate) fn not_signed_in(alias: &str) -> Error {
    Error::new(
        Code::AccountNotSignedIn,
        format!("account {alias:?} is not signed in"),
    )
    .hint(format!(
        "ask the user to run: airlock account login {alias}"
    ))
}

fn covers_origin(a: &Account, origin: &str) -> bool {
    url::Url::parse(origin).is_ok_and(|u| u.host_str().is_some_and(|h| a.covers(h)))
}

impl Binding {
    /// Takes over a dump and returns its origin, if the account covers it.
    /// `own_tab` tells whether it comes from a tab that has the session storage.
    fn merge(
        &self,
        state: &mut StorageState,
        dump: &Value,
        own_tab: bool,
        interactive: bool,
    ) -> Option<String> {
        let d: Dump = serde_json::from_str(dump.as_str()?).ok()?;
        if !covers_origin(self.account(), &d.origin) {
            return None;
        }
        // The page never had what is stored, so what it has says nothing about it.
        // Unless the user has just signed in there.
        if !interactive && self.unrestored.lock().origins.contains(&d.origin) {
            return Some(d.origin);
        }
        let o = state.origins.entry(d.origin.clone()).or_default();
        o.local = d.local;
        if own_tab {
            o.session = d.session;
        }
        if let Some(idb) = d.idb {
            o.idb = with_skipped(idb, &o.idb);
        }
        Some(d.origin)
    }
}

/// Fills in what a dump had to leave out from the one before it.
fn with_skipped(mut new: Value, old: &Value) -> Value {
    fn named<'a>(list: &'a Value, name: &Value) -> Option<&'a Value> {
        list.as_array()?.iter().find(|x| x["name"] == *name)
    }
    let Some(dbs) = new.as_array_mut() else {
        return new;
    };
    dbs.retain_mut(|db| {
        let before = named(old, &db["name"]);
        if db["skipped"] == true {
            return before.is_some_and(|b| {
                *db = b.clone();
                true
            });
        }
        for s in db["stores"].as_array_mut().into_iter().flatten() {
            let Some(o) = s.as_object_mut() else { continue };
            if o.remove("skipped").is_none() {
                continue;
            }
            if let Some(b) = before.and_then(|b| named(&b["stores"], &o["name"])) {
                o.insert("rows".into(), b["rows"].clone());
            }
        }
        true
    });
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_storage_keeps_its_last_copy() {
        let old = json!([
            { "name": "a", "stores": [{ "name": "s", "rows": [[1, 1]] }, { "name": "t", "rows": [[2, 2]] }] },
            { "name": "b", "stores": [] },
        ]);
        let new = json!([
            { "name": "a", "stores": [
                { "name": "s", "rows": [], "skipped": true }, { "name": "t", "rows": [] },
                { "name": "u", "rows": [], "skipped": true },
            ] },
            { "name": "b", "skipped": true },
            { "name": "c", "skipped": true },
        ]);
        assert_eq!(
            with_skipped(new, &old),
            json!([
                { "name": "a", "stores": [
                    { "name": "s", "rows": [[1, 1]] }, { "name": "t", "rows": [] },
                    { "name": "u", "rows": [] },
                ] },
                { "name": "b", "stores": [] },
            ])
        );
    }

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
}
