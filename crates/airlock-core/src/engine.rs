//! Owns the browser process, routes its events to sessions, and keeps a small
//! pool of ready-made contexts.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use airlock_cdp::{BrowserProcess, Cdp, Event, LaunchOptions};
use airlock_vault::{Account, Guard, Lease, Login, Vault};
use futures_util::future::join_all;
use parking_lot::Mutex;
use rand::Rng;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::account::{Binding, blocking};
use crate::config::EngineConfig;
use crate::egress::{Egress, EgressPolicy};
use crate::error::{Code, Error, Result};
use crate::history::About;
use crate::relogin::Attempts;
use crate::session::Session;

#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    pub goal: String,
    /// Load images, media and fonts.
    pub visual: bool,
    /// Sign in with this stored account.
    pub account: Option<String>,
    /// Work on a copy of the account that cannot change anything. Any number of them
    /// can be open, next to the one session that has the account itself.
    pub read_only: bool,
    /// Where the session will go first. Checked against the account's sites before
    /// any work is done; opening does not navigate.
    pub url: Option<url::Url>,
    /// Watches the agent at least this closely, whatever the account says. It also counts
    /// without an account.
    pub limit: Option<Guard>,
    /// How long a call waits for the user, if other than usual.
    pub patience: Option<Duration>,
    /// Who opens it, by the name they gave themselves.
    pub agent: Option<String>,
    /// The task it is for, if it was given in the app.
    pub task: Option<String>,
}

/// A program that uses the tools from outside.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Client {
    pub name: String,
    /// Seconds since it last did something.
    pub idle: u64,
}

pub struct Engine {
    cfg: EngineConfig,
    browser: tokio::sync::Mutex<Option<Arc<Browser>>>,
    launches: AtomicU64,
    /// Shared with the engine that signs in, so that both are locked together.
    vault: Arc<Mutex<Option<Arc<Vault>>>>,
    /// Accounts are opened one at a time, so that a second caller finds the first
    /// one's session instead of a half-open one.
    /// Copies may be opened at the same time, but not while the vault is being locked.
    opening: tokio::sync::RwLock<()>,
    /// The engine whose window the user is signing in with.
    signing: Mutex<Weak<Engine>>,
    /// How often accounts were signed in with a stored login.
    attempts: Arc<Attempts>,
    /// When old history was last deleted.
    pub(crate) tidied: Mutex<Option<Instant>>,
    /// Those who said their name, and when they last did something.
    clients: Mutex<BTreeMap<u64, (String, Instant)>>,
}

struct Browser {
    cdp: Cdp,
    routes: Mutex<Routes>,
    warm: Mutex<VecDeque<Arc<Session>>>,
    warming: tokio::sync::Mutex<()>,
    process: Mutex<Option<BrowserProcess>>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Reaping the process and deleting its profile can block for a second.
        if let Some(p) = self.process.lock().take() {
            std::thread::spawn(move || drop(p));
        }
    }
}

#[derive(Default)]
struct Routes {
    /// Sessions handed to agents, by public id.
    open: HashMap<String, Arc<Session>>,
    by_context: HashMap<String, Arc<Session>>,
    by_sid: HashMap<Arc<str>, Arc<Session>>,
}

impl Engine {
    pub fn new(cfg: EngineConfig) -> Arc<Self> {
        Self::with_vault(cfg, Arc::default())
    }

    /// An engine with other settings that takes the place of this one, once this one is
    /// shut down. The vault stays unlocked and open questions stay where they are.
    pub fn rebuilt(&self, cfg: EngineConfig) -> Arc<Self> {
        let cfg = EngineConfig {
            approvals: self.cfg.approvals.clone(),
            vault: self.cfg.vault.clone(),
            ..cfg
        };
        Self::with_vault(cfg, self.vault.clone())
    }

    /// An engine for the user themselves, with visible windows and the same vault.
    pub(crate) fn interactive(&self) -> Arc<Self> {
        let cfg = EngineConfig {
            interactive: true,
            // Tests sign in without a window.
            headless: self.cfg.interactive && self.cfg.headless,
            warm_sessions: 0,
            block_trackers: false,
            max_tabs: 100,
            ..self.cfg.clone()
        };
        let engine = Self::with_vault(cfg, self.vault.clone());
        *self.signing.lock() = Arc::downgrade(&engine);
        engine
    }

    fn with_vault(cfg: EngineConfig, vault: Arc<Mutex<Option<Arc<Vault>>>>) -> Arc<Self> {
        let engine = Arc::new(Self {
            cfg,
            browser: tokio::sync::Mutex::new(None),
            launches: AtomicU64::new(0),
            vault,
            opening: tokio::sync::RwLock::new(()),
            signing: Mutex::default(),
            attempts: Arc::default(),
            tidied: Mutex::default(),
            clients: Mutex::default(),
        });
        tokio::spawn(reap_idle(Arc::downgrade(&engine)));
        engine
    }

    pub fn config(&self) -> &EngineConfig {
        &self.cfg
    }

    /// The programs that are connected from outside, in the order they came.
    pub fn clients(&self) -> Vec<Client> {
        let all = self.clients.lock();
        let one = |(name, at): &(String, Instant)| Client {
            name: name.clone(),
            idle: at.elapsed().as_secs(),
        };
        all.values().map(one).collect()
    }

    /// Notes that a client is there, or with `None` that it has left.
    pub(crate) fn client(&self, id: u64, name: Option<String>) {
        let mut all = self.clients.lock();
        match name {
            Some(n) => drop(all.insert(id, (n, Instant::now()))),
            None => drop(all.remove(&id)),
        }
    }

    /// Starts the browser ahead of the first request.
    pub async fn warm_up(&self) -> Result<()> {
        self.browser().await.map(drop)
    }

    async fn browser(&self) -> Result<Arc<Browser>> {
        let mut slot = self.browser.lock().await;
        if let Some(b) = slot.as_ref().filter(|b| !b.cdp.is_closed()) {
            return Ok(b.clone());
        }
        // Release a dead browser before starting its replacement, and the accounts its
        // sessions had open.
        if let Some(dead) = slot.take() {
            dead.release_accounts();
        }
        let b = Browser::start(&self.cfg).await?;
        self.launches.fetch_add(1, Ordering::Relaxed);
        *slot = Some(b.clone());
        drop(slot);
        b.refill(&self.cfg);
        Ok(b)
    }

    async fn current(&self) -> Option<Arc<Browser>> {
        self.browser
            .lock()
            .await
            .clone()
            .filter(|b| !b.cdp.is_closed())
    }

    /// The account store, created on first use.
    pub async fn vault(self: &Arc<Self>) -> Result<Arc<Vault>> {
        let this = self.clone();
        blocking(move || {
            let mut slot = this.vault.lock();
            if let Some(v) = slot.as_ref() {
                return Ok(v.clone());
            }
            let v = Vault::open(&this.cfg.vault.dir, &this.cfg.vault.keys, None)?;
            Ok(slot.insert(v).clone())
        })
        .await
    }

    /// Whether the vault takes a passphrase that has not been given yet.
    pub async fn vault_locked(self: &Arc<Self>) -> Result<bool> {
        let this = self.clone();
        blocking(move || Ok(this.vault.lock().is_none() && Vault::is_locked(&this.cfg.vault.dir)?))
            .await
    }

    /// Opens the vault with its passphrase, until `lock_vault` or the end.
    pub async fn unlock_vault(self: &Arc<Self>, passphrase: Zeroizing<String>) -> Result<()> {
        let this = self.clone();
        blocking(move || {
            let cfg = &this.cfg.vault;
            let v = Vault::open(&cfg.dir, &cfg.keys, Some(&passphrase))?;
            *this.vault.lock() = Some(v);
            Ok(())
        })
        .await
    }

    /// Saves and closes all signed-in sessions and forgets the vault's key.
    pub async fn lock_vault(self: &Arc<Self>) -> Result<()> {
        // Nobody may open an account in between.
        let _one = self.opening.write().await;
        self.end_signing_in().await;
        let open = self.sessions().await;
        let signed_in = open.iter().filter(|s| s.account.get().is_some());
        let why = "Airlock was locked";
        join_all(signed_in.map(|s| self.close_because(&s.id, why))).await;
        *self.vault.lock() = None;
        Ok(())
    }

    /// Sets, changes or removes the vault's passphrase.
    /// Changes what agents may do with an account, also in the session that has it open.
    pub async fn set_guard(self: &Arc<Self>, name: &str, guard: Guard) -> Result<()> {
        let (vault, alias) = (self.vault().await?, name.to_string());
        blocking(move || vault.set_guard(&alias, guard)).await?;
        for s in self.sessions().await {
            if let Some(b) = s.account.get()
                && b.account().alias.eq_ignore_ascii_case(name)
            {
                b.set_guard(guard);
            }
        }
        Ok(())
    }

    /// Stores what signs an account in again when its login has expired, or forgets it.
    pub async fn set_login(self: &Arc<Self>, name: &str, login: Option<Login>) -> Result<()> {
        let host = match &login {
            Some(l) => {
                let url = crate::action::parse_web_url(&l.url)?;
                let host = url.host_str().unwrap_or_default().to_string();
                let local = host == "localhost"
                    || host.ends_with(".localhost")
                    || self.cfg.private_hosts.contains(&host);
                if url.scheme() != "https" && !local {
                    return Err(Error::bad(
                        "the address has to start with https, or the password could be read on its way",
                    ));
                }
                if l.user.trim().is_empty() || l.password.is_empty() {
                    return Err(Error::bad("a name and a password are needed"));
                }
                if let Some(t) = &l.totp {
                    crate::totp::Totp::parse(t)?;
                }
                Some(host)
            }
            None => None,
        };
        let vault = self.vault().await?;
        let (alias, to, new) = (name.to_string(), host.clone(), login.clone());
        let id = vault.account(name)?.id;
        blocking(move || vault.set_login(&alias, to.as_deref().zip(login.as_ref()))).await?;
        // Storing it again, even the same, means that it may be tried again.
        self.attempts.renewed(&id);
        for s in self.sessions().await {
            if let Some(b) = s.account.get()
                && b.account().alias.eq_ignore_ascii_case(name)
            {
                if let Some(l) = &new {
                    b.hide_login(l);
                }
                b.set_login_host(host.clone());
            }
        }
        Ok(())
    }

    pub async fn set_passphrase(
        self: &Arc<Self>,
        current: Option<Zeroizing<String>>,
        new: Option<Zeroizing<String>>,
    ) -> Result<()> {
        let v = self.vault().await?;
        let keys = self.cfg.vault.keys.clone();
        blocking(move || {
            let text = |p: &Option<Zeroizing<String>>| p.as_ref().map(|p| p.to_string());
            let (current, new) = (Zeroizing::new(text(&current)), Zeroizing::new(text(&new)));
            v.set_passphrase(&*keys, current.as_deref(), new.as_deref())
        })
        .await
    }

    /// Stored accounts. Does not create a vault just to find it empty.
    pub async fn accounts(self: &Arc<Self>) -> Result<Vec<Account>> {
        let dir = self.cfg.vault.dir.clone();
        if !blocking(move || Ok(Vault::exists(&dir))).await? {
            return Ok(Vec::new());
        }
        let v = self.vault().await?;
        blocking(move || v.accounts()).await
    }

    async fn lease(self: &Arc<Self>, alias: &str) -> Result<Lease> {
        let using = |s: &Arc<Session>| {
            let b = s.account.get().filter(|b| !b.snapshot);
            b.is_some_and(|b| b.account().alias.eq_ignore_ascii_case(alias))
        };
        // One that is closing frees the account as soon as it is saved.
        if let Some(b) = self.current().await {
            for _ in 0..400 {
                let between = all_sessions(&b)
                    .iter()
                    .any(|s| using(s) && !b.routes.lock().open.contains_key(&s.id));
                if !between {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        for s in self.sessions().await {
            if using(&s) {
                return Err(Error::new(
                    Code::AccountInUse,
                    format!("account {alias:?} is already open as session {}", s.id),
                )
                .hint("use that session, or close it first; to only look around, open a copy with read_only"));
            }
        }
        let v = self.vault().await.inspect_err(|e| {
            if e.code == Code::VaultLocked {
                self.cfg.approvals.locked_out();
            }
        })?;
        let name = alias.to_string();
        let lease = blocking(move || v.lease(&name)).await?;
        if lease.account.saved.is_none() && !self.cfg.interactive {
            return Err(crate::account::not_signed_in(alias));
        }
        Ok(lease)
    }

    /// A copy of an account as it is now.
    async fn copy(self: &Arc<Self>, alias: &str) -> Result<Binding> {
        let v = self.vault().await.inspect_err(|e| {
            if e.code == Code::VaultLocked {
                self.cfg.approvals.locked_out();
            }
        })?;
        let name = alias.to_string();
        let lease = blocking(move || v.peek(&name)).await?;
        let open = self.sessions().await.into_iter().find(|s| {
            let b = s.account.get().filter(|b| !b.snapshot);
            b.is_some_and(|b| b.account().id == lease.account.id)
        });
        let state = match open {
            Some(s) => {
                // It may have moved on since the last save.
                let _ = s.save_account(false).await;
                Some(s.account.get().expect("checked").state().await)
            }
            None => None,
        };
        Binding::snapshot(lease, state, self.attempts.clone()).await
    }

    pub async fn open_session(self: &Arc<Self>, opts: OpenOptions) -> Result<Arc<Session>> {
        // On its own task: a caller that gives up halfway must not leave behind a
        // session nobody knows about, holding its account.
        let (tx, rx) = tokio::sync::oneshot::channel();
        let this = self.clone();
        tokio::spawn(async move {
            let opened = this.open(opts).await;
            if let Err(Ok(s)) = tx.send(opened) {
                let _ = this.close_session(&s.id).await;
            }
        });
        rx.await
            .unwrap_or_else(|_| Err(Error::new(Code::Internal, "opening the session failed")))
    }

    async fn open(self: &Arc<Self>, opts: OpenOptions) -> Result<Arc<Session>> {
        if opts.read_only && opts.account.is_none() {
            return Err(Error::bad("read_only needs an account"));
        }
        let (_one, _some);
        match opts.account {
            Some(_) if opts.read_only => _some = self.opening.read().await,
            Some(_) => _one = self.opening.write().await,
            None => {}
        }
        let b = self.browser().await?;
        let binding = match &opts.account {
            Some(alias) => {
                let binding = if opts.read_only {
                    self.copy(alias).await?
                } else {
                    let lease = self.lease(alias).await?;
                    Binding::new(lease, self.cfg.interactive, self.attempts.clone()).await?
                };
                if let Some(u) = opts.url.as_ref().filter(|_| !self.cfg.interactive) {
                    crate::action::check_site(binding.account(), u)?;
                }
                Some(binding)
            }
            None => None,
        };
        let full = || {
            Error::new(Code::SessionLimit, "too many open sessions")
                .hint("close sessions you no longer need")
        };
        if b.routes.lock().open.len() >= self.cfg.max_sessions {
            return Err(full());
        }
        let s = b.take_session(&self.cfg).await?;
        b.refill(&self.cfg);
        let about = About {
            session: s.id.clone(),
            account: binding.as_ref().map(|b| b.account().alias.clone()),
            copy: opts.read_only,
            goal: opts.goal.clone(),
            url: opts.url.as_ref().map(|u| crate::redact::url(u.as_str())),
            agent: opts.agent.clone(),
            task: opts.task.clone(),
        };
        let sids: Vec<Arc<str>> = {
            let mut st = s.state.lock();
            st.goal = opts.goal;
            st.agent = opts.agent;
            st.task = opts.task;
            st.visual |= opts.visual;
            st.started = crate::history::now_ms();
            st.last_used = std::time::Instant::now();
            st.tabs.values().map(|t| t.sid.clone()).collect()
        };
        if let Some(p) = opts.patience {
            *s.patience.lock() = p;
        }
        let watched = binding.is_some() || opts.limit.is_some();
        if let Some(g) = opts.limit {
            let _ = s.limit.set(g);
        }
        if let Some(b) = binding {
            b.hide_stored_login().await;
            let _ = s.account.set(b);
        }
        if opts.visual || watched {
            for sid in sids {
                s.apply_resource_rules(&sid);
            }
        }
        if let Err(e) = s.restore_account().await {
            b.dispose(&s).await;
            return Err(e);
        }
        let there = {
            let mut r = b.routes.lock();
            if r.open.len() < self.cfg.max_sessions {
                r.open.insert(s.id.clone(), s.clone());
                true
            } else {
                false
            }
        };
        if there {
            self.start_log(&s, about).await;
            let goal = s.state.lock().goal.clone();
            s.heard(&goal);
            return Ok(s);
        }
        b.dispose(&s).await;
        Err(full())
    }

    pub async fn session(&self, id: &str) -> Result<Arc<Session>> {
        let found = match self.current().await {
            Some(b) => b.routes.lock().open.get(id).cloned(),
            None => None,
        };
        found.ok_or_else(|| {
            Error::new(Code::SessionNotFound, format!("no session {id:?}"))
                .hint("sessions end when closed, after 30 idle minutes, or if the browser restarts; open a new one")
        })
    }

    pub async fn sessions(&self) -> Vec<Arc<Session>> {
        match self.current().await {
            Some(b) => {
                let mut v: Vec<_> = b.routes.lock().open.values().cloned().collect();
                v.sort_by(|a, b| a.id.cmp(&b.id));
                v
            }
            None => Vec::new(),
        }
    }

    pub async fn close_session(&self, id: &str) -> Result<()> {
        self.close_because(id, "the agent was done").await
    }

    /// `why` is for the history.
    pub async fn close_because(&self, id: &str, why: &'static str) -> Result<()> {
        let s = self.session(id).await?;
        if let Some(b) = self.current().await {
            if b.routes.lock().open.remove(id).is_none() {
                return Ok(());
            }
            s.state.lock().closed = true;
            // On its own task: a caller that gives up must not cut a save short.
            let _ = tokio::spawn(async move {
                save_last(&s).await;
                s.end_log(why).await;
                b.dispose(&s).await;
            })
            .await;
        }
        Ok(())
    }

    /// The scratch folder of the running browser.
    #[doc(hidden)]
    pub async fn profile_for_test(&self) -> Option<std::path::PathBuf> {
        let b = self.browser.lock().await.clone()?;
        let process = b.process.lock();
        process.as_ref()?.profile().map(Into::into)
    }

    /// Ends the browser behind the engine's back.
    #[doc(hidden)]
    pub async fn kill_browser_for_test(&self) {
        if let Some(b) = self.current().await {
            let _ = b.cdp.call(None, "Browser.close", json!({})).await;
            while !b.cdp.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    /// Closes the window for signing in and keeps what was done in it.
    async fn end_signing_in(&self) {
        let engine = self.signing.lock().upgrade();
        if let Some(e) = engine {
            Box::pin(e.shutdown()).await;
        }
    }

    /// Closes the browser and everything in it.
    pub async fn shutdown(&self) {
        self.end_signing_in().await;
        let b = self.browser.lock().await.take();
        if let Some(b) = b {
            b.warm.lock().clear();
            let open: Vec<_> = b.routes.lock().open.values().cloned().collect();
            join_all(open.iter().map(async |s| {
                save_last(s).await;
                s.end_log("Airlock was closed").await;
            }))
            .await;
            for b in open.iter().filter_map(|s| s.account.get()) {
                b.release();
            }
            // Beyond that nothing in the browser is worth a graceful exit: sessions
            // live in memory and the profile is scratch.
            *b.routes.lock() = Routes::default();
            let process = b.process.lock().take();
            let _ = tokio::task::spawn_blocking(move || drop(process)).await;
        }
    }
}

/// Saves a session's account before the session goes away.
async fn save_last(s: &Arc<Session>) {
    let saved = tokio::time::timeout(Duration::from_secs(20), s.save_account(true)).await;
    if !matches!(saved, Ok(Ok(()))) {
        tracing::warn!("account state of session {} was not saved: {saved:?}", s.id);
    }
}

async fn reap_idle(engine: Weak<Engine>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let Some(e) = engine.upgrade() else { return };
        for s in e.sessions().await {
            // A session in the middle of an operation is not idle.
            let Ok(op) = s.op.try_lock() else { continue };
            let idle = s.state.lock().last_used.elapsed() > e.cfg.idle_timeout;
            if idle {
                // Whoever gets the lock after us finds the session closed.
                s.state.lock().closed = true;
                drop(op);
                tracing::info!("closing idle session {}", s.id);
                let _ = e.close_because(&s.id, "nothing happened for a while").await;
            }
        }
    }
}

impl Browser {
    /// Nothing more can be saved once the browser is gone.
    fn release_accounts(&self) {
        for s in self.routes.lock().by_context.values() {
            if let Some(b) = s.account.get() {
                b.release();
            }
            s.approvals.session_closed(&s.id);
            let s = s.clone();
            tokio::spawn(async move { s.end_log("the browser stopped").await });
        }
    }

    async fn start(cfg: &EngineConfig) -> Result<Arc<Self>> {
        let (w, h) = cfg.viewport;
        let opts = LaunchOptions {
            executable: cfg.executable.clone(),
            headless: cfg.headless,
            window_size: Some((w, h)),
            extra_args: vec![],
        };
        // Process creation blocks; keep it off the async workers.
        let (process, cdp, events) =
            tokio::task::spawn_blocking(move || airlock_cdp::launch(&opts))
                .await
                .map_err(|e| Error::new(Code::Internal, e.to_string()))??;
        let version = cdp.call(None, "Browser.getVersion", json!({})).await?;
        let b = Arc::new(Self {
            cdp: cdp.clone(),
            routes: Mutex::default(),
            warm: Mutex::default(),
            warming: tokio::sync::Mutex::new(()),
            process: Mutex::new(Some(process)),
        });
        tokio::spawn(route_events(Arc::downgrade(&b), events));
        cdp.call(
            None,
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
        )
        .await?;
        tracing::info!("browser started: {}", version["product"]);
        Ok(b)
    }

    /// Tops the warm pool up in the background.
    fn refill(self: &Arc<Self>, cfg: &EngineConfig) {
        let this = self.clone();
        let cfg = cfg.clone();
        tokio::spawn(async move {
            let _one = this.warming.lock().await;
            while this.warm.lock().len() < cfg.warm_sessions && !this.cdp.is_closed() {
                match this.create_session(&cfg).await {
                    Ok(s) => this.warm.lock().push_back(s),
                    Err(e) => {
                        tracing::warn!("could not prepare a session: {e}");
                        return;
                    }
                }
            }
        });
    }

    /// A ready session from the pool, or a new one. Creation runs in its own task:
    /// if the caller gives up, the session joins the pool instead of leaking.
    async fn take_session(self: &Arc<Self>, cfg: &EngineConfig) -> Result<Arc<Session>> {
        loop {
            if let Some(s) = self.warm.lock().pop_front() {
                return Ok(s);
            }
            let (this, cfg) = (self.clone(), cfg.clone());
            tokio::spawn(async move {
                let s = this.create_session(&cfg).await?;
                this.warm.lock().push_back(s);
                Ok::<_, Error>(())
            })
            .await
            .map_err(|e| Error::new(Code::Internal, e.to_string()))??;
        }
    }

    async fn create_session(self: &Arc<Self>, cfg: &EngineConfig) -> Result<Arc<Session>> {
        let egress = Egress::start(EgressPolicy {
            block_trackers: cfg.block_trackers,
            private_hosts: cfg.private_hosts.clone(),
        })
        .await
        .map_err(|e| Error::new(Code::Internal, format!("egress guard: {e}")))?;
        let r = self
            .cdp
            .call(
                None,
                "Target.createBrowserContext",
                json!({
                    "disposeOnDetach": true,
                    "proxyServer": egress.proxy_url(),
                    // Loopback is normally exempt from proxies; it must not be.
                    "proxyBypassList": "<-loopback>",
                }),
            )
            .await?;
        let context = r["browserContextId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let id = format!("s{:08x}", rand::rng().random::<u32>());
        let downloads = cfg.downloads_dir.join(&id);
        self.cdp.send(
            None,
            "Browser.setDownloadBehavior",
            json!({
                "behavior": "deny",
                "browserContextId": context,
                "eventsEnabled": true,
            }),
        );
        for name in [
            "geolocation",
            "notifications",
            "clipboard-read",
            "clipboard-write",
            "camera",
            "microphone",
            "midi",
            "local-fonts",
        ] {
            self.cdp.send(
                None,
                "Browser.setPermission",
                json!({ "permission": { "name": name }, "setting": "denied", "browserContextId": context }),
            );
        }
        let s = Session::new(
            id,
            self.cdp.clone(),
            context.clone(),
            egress,
            downloads,
            cfg,
        );
        self.routes.lock().by_context.insert(context, s.clone());
        if let Err(e) = s.new_tab().await {
            self.dispose(&s).await;
            return Err(e);
        }
        Ok(s)
    }

    async fn dispose(&self, s: &Arc<Session>) {
        s.state.lock().closed = true;
        s.approvals.session_closed(&s.id);
        if let Some(b) = s.account.get() {
            b.release();
        }
        {
            let mut r = self.routes.lock();
            r.open.remove(&s.id);
            r.by_context.remove(&s.context_id);
            r.by_sid.retain(|_, v| !Arc::ptr_eq(v, s));
        }
        let _ = self
            .cdp
            .call(
                None,
                "Target.disposeBrowserContext",
                json!({ "browserContextId": s.context_id }),
            )
            .await;
        s.egress.close();
        // Leaves the directory alone when it holds files the agent asked for.
        let _ = std::fs::remove_dir(&s.downloads);
        let uploads = std::mem::take(&mut s.state.lock().uploads);
        let _ = tokio::task::spawn_blocking(move || drop(uploads)).await;
    }
}

async fn route_events(browser: Weak<Browser>, mut events: mpsc::UnboundedReceiver<Event>) {
    while let Some(ev) = events.recv().await {
        let Some(b) = browser.upgrade() else { return };
        route(&b, ev);
        b.cdp.event_handled();
    }
    if let Some(b) = browser.upgrade() {
        b.release_accounts();
    }
}

fn route(b: &Arc<Browser>, ev: Event) {
    let p = &ev.params;
    match (ev.method.as_str(), &ev.session) {
        ("Target.attachedToTarget", from) => {
            let sid: Arc<str> = p["sessionId"].as_str().unwrap_or_default().into();
            let info = &p["targetInfo"];
            let ctx = info["browserContextId"].as_str().unwrap_or_default();
            let kind = info["type"].as_str().unwrap_or_default();
            let owner = {
                let mut r = b.routes.lock();
                let s = match from {
                    Some(parent) => r.by_sid.get(parent).cloned(),
                    None => r.by_context.get(ctx).cloned(),
                };
                if let Some(s) = &s {
                    r.by_sid.insert(sid.clone(), s.clone());
                }
                s
            };
            match (owner, from, kind) {
                (Some(s), None, "page") => s.attach_page(sid, info),
                (Some(s), Some(parent), _) => s.attach_child(parent, sid, info),
                (Some(s), None, _) => s.attach_worker(sid, info),
                (None, _, _) => {
                    // Nothing of ours: the default context, or a closing session.
                    b.cdp
                        .send(Some(&sid), "Runtime.runIfWaitingForDebugger", json!({}));
                    if kind == "page" {
                        b.cdp.send(
                            None,
                            "Target.closeTarget",
                            json!({ "targetId": info["targetId"] }),
                        );
                    }
                }
            }
        }
        ("Target.detachedFromTarget", _) => {
            let sid = p["sessionId"].as_str().unwrap_or_default();
            let s = b.routes.lock().by_sid.remove(sid);
            if let Some(s) = s {
                s.detach(sid);
            }
        }
        ("Browser.downloadWillBegin", None) => {
            let frame = p["frameId"].as_str().unwrap_or_default();
            // The frame may be gone already (a link opened in a new tab closes it),
            // so fall back to the only session that is expecting a file.
            let all = all_sessions(b);
            let owner = all.iter().find(|s| s.owns_frame(frame)).or_else(|| {
                let mut wanting = all.iter().filter(|s| s.wants_download());
                wanting.next().filter(|_| wanting.next().is_none())
            });
            if let Some(s) = owner {
                s.download_started(
                    p["guid"].as_str().unwrap_or_default(),
                    p["suggestedFilename"].as_str().unwrap_or_default(),
                    frame,
                );
            }
        }
        ("Browser.downloadProgress", None) => {
            let (guid, state) = (str_field(p, "guid"), str_field(p, "state"));
            let received = p["receivedBytes"].as_f64().unwrap_or(0.0) as u64;
            for s in all_sessions(b) {
                if s.download_progress(guid, state, received) {
                    break;
                }
            }
        }
        (method, Some(sid)) => {
            let s = b.routes.lock().by_sid.get(sid).cloned();
            if let Some(s) = s {
                s.on_event(sid, method, p);
            }
        }
        _ => {}
    }
}

fn str_field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

fn all_sessions(b: &Browser) -> Vec<Arc<Session>> {
    b.routes.lock().by_context.values().cloned().collect()
}
