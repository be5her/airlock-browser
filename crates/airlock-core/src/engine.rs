//! Owns the browser process, routes its events to sessions, and keeps a small
//! pool of ready-made contexts.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use airlock_cdp::{BrowserProcess, Cdp, Event, LaunchOptions};
use airlock_vault::{Account, Lease, Vault};
use futures_util::future::join_all;
use parking_lot::Mutex;
use rand::Rng;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::account::{Binding, blocking};
use crate::config::EngineConfig;
use crate::egress::{Egress, EgressPolicy};
use crate::error::{Code, Error, Result};
use crate::session::Session;

#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    pub goal: String,
    /// Load images, media and fonts.
    pub visual: bool,
    /// Sign in with this stored account.
    pub account: Option<String>,
}

pub struct Engine {
    cfg: EngineConfig,
    browser: tokio::sync::Mutex<Option<Arc<Browser>>>,
    launches: AtomicU64,
    vault: Mutex<Option<Arc<Vault>>>,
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
        let engine = Arc::new(Self {
            cfg,
            browser: tokio::sync::Mutex::new(None),
            launches: AtomicU64::new(0),
            vault: Mutex::new(None),
        });
        tokio::spawn(reap_idle(Arc::downgrade(&engine)));
        engine
    }

    pub fn config(&self) -> &EngineConfig {
        &self.cfg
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
        // Release a dead browser before starting its replacement.
        *slot = None;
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
            let v = Vault::open(&this.cfg.vault.dir, &*this.cfg.vault.keys)?;
            Ok(slot.insert(v).clone())
        })
        .await
    }

    /// Stored accounts. Does not create a vault just to find it empty.
    pub async fn accounts(self: &Arc<Self>) -> Result<Vec<Account>> {
        if !Vault::exists(&self.cfg.vault.dir) {
            return Ok(Vec::new());
        }
        let v = self.vault().await?;
        blocking(move || v.accounts()).await
    }

    async fn lease(self: &Arc<Self>, alias: &str) -> Result<Lease> {
        for s in self.sessions().await {
            if let Some(b) = s.account.get()
                && b.account().alias.eq_ignore_ascii_case(alias)
            {
                return Err(Error::new(
                    Code::AccountInUse,
                    format!("account {alias:?} is already open as session {}", s.id),
                )
                .hint("use that session, or close it first"));
            }
        }
        let v = self.vault().await?;
        let name = alias.to_string();
        let lease = blocking(move || v.lease(&name)).await?;
        if lease.account.saved.is_none() && !self.cfg.interactive {
            return Err(Error::new(
                Code::AccountNotSignedIn,
                format!("account {alias:?} has not been signed in yet"),
            )
            .hint(format!(
                "ask the user to run: airlock account login {alias}"
            )));
        }
        Ok(lease)
    }

    pub async fn open_session(self: &Arc<Self>, opts: OpenOptions) -> Result<Arc<Session>> {
        let binding = match &opts.account {
            Some(alias) => Some(Binding::new(self.lease(alias).await?).await?),
            None => None,
        };
        let b = self.browser().await?;
        let full = || {
            Error::new(Code::SessionLimit, "too many open sessions")
                .hint("close sessions you no longer need")
        };
        if b.routes.lock().open.len() >= self.cfg.max_sessions {
            return Err(full());
        }
        let s = b.take_session(&self.cfg).await?;
        b.refill(&self.cfg);
        let sids: Vec<Arc<str>> = {
            let mut st = s.state.lock();
            st.goal = opts.goal;
            st.visual |= opts.visual;
            st.last_used = std::time::Instant::now();
            st.tabs.values().map(|t| t.sid.clone()).collect()
        };
        let signed_in = binding.is_some();
        if let Some(b) = binding {
            let _ = s.account.set(b);
        }
        if opts.visual || signed_in {
            for sid in sids {
                s.apply_resource_rules(&sid);
            }
        }
        if let Err(e) = s.restore_account().await {
            b.dispose(&s).await;
            return Err(e);
        }
        {
            let mut r = b.routes.lock();
            if r.open.len() < self.cfg.max_sessions {
                r.open.insert(s.id.clone(), s.clone());
                return Ok(s);
            }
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
        let s = self.session(id).await?;
        if let Some(b) = self.current().await {
            // On its own task: a caller that gives up must not cut a save short.
            let _ = tokio::spawn(async move {
                save_last(&s).await;
                b.dispose(&s).await;
            })
            .await;
        }
        Ok(())
    }

    /// Closes the browser and everything in it.
    pub async fn shutdown(&self) {
        let b = self.browser.lock().await.take();
        if let Some(b) = b {
            b.warm.lock().clear();
            let open: Vec<_> = b.routes.lock().open.values().cloned().collect();
            join_all(open.iter().map(save_last)).await;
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
    let saved = tokio::time::timeout(Duration::from_secs(10), s.save_account(true)).await;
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
            let idle =
                s.op.try_lock().is_ok() && s.state.lock().last_used.elapsed() > e.cfg.idle_timeout;
            if idle {
                tracing::info!("closing idle session {}", s.id);
                let _ = e.close_session(&s.id).await;
            }
        }
    }
}

impl Browser {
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
    }
}

async fn route_events(browser: Weak<Browser>, mut events: mpsc::UnboundedReceiver<Event>) {
    while let Some(ev) = events.recv().await {
        let Some(b) = browser.upgrade() else { return };
        route(&b, ev);
        b.cdp.event_handled();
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
                (Some(s), None, _) => s.attach_worker(sid),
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
