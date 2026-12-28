//! One isolated browsing session: a browser context, its tabs, and the state we
//! mirror from browser events.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use airlock_cdp::{Cdp, CdpError};
use base64::Engine as _;
use futures_util::future::join_all;
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::egress::{Denial, Egress};
use crate::error::{Code, Error, Result};
use crate::network::{MAX_BODY, NetLog, PendingRequest, RequestKey};
use crate::snapshot::{FrameSnap, PageView, clip};

const INJECT: &str = include_str!("inject.js");
const WORLD: &str = "airlock";

pub struct Session {
    pub id: String,
    pub(crate) cdp: Cdp,
    pub(crate) context_id: String,
    pub(crate) egress: Arc<Egress>,
    pub(crate) downloads: PathBuf,
    user_agent: String,
    max_tabs: usize,
    pub(crate) state: Mutex<State>,
    /// Serialises agent operations; holds what the agent last saw of each tab.
    pub(crate) op: tokio::sync::Mutex<HashMap<u32, PageView>>,
}

pub(crate) struct State {
    pub goal: String,
    pub visual: bool,
    pub closed: bool,
    pub last_used: Instant,
    pub tabs: BTreeMap<u32, Tab>,
    pub active: u32,
    next_tab: u32,
    next_doc: u32,
    /// Document ordinal (the number before `e` in a ref) to frame id.
    docs: HashMap<u32, String>,
    /// CDP session to tab, for pages and the frames and workers beneath them.
    sids: HashMap<Arc<str>, u32>,
    pub notices: VecDeque<String>,
    pub net: NetLog,
    /// How to answer the next confirm/prompt dialog.
    pub dialog: DialogAnswer,
    downloads: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum DialogAnswer {
    #[default]
    Dismiss,
    Accept(Option<String>),
}

pub(crate) struct Tab {
    pub sid: Arc<str>,
    pub target_id: String,
    pub main_frame: String,
    pub url: String,
    pub ready: bool,
    pub crashed: bool,
    pub frames: HashMap<String, Frame>,
    pub loading: bool,
    pub dom_ready: bool,
    pub navigations: u64,
    pub status: Option<u16>,
    inflight: HashMap<RequestKey, Instant>,
    last_net: Instant,
}

#[derive(Clone)]
pub(crate) struct Frame {
    pub parent: Option<String>,
    pub sid: Arc<str>,
    /// (document ordinal, execution context)
    pub doc: Option<(u32, i64)>,
    order: u32,
}

/// A frame resolved from an element ref.
pub(crate) struct FrameRef {
    pub frame: String,
    pub sid: Arc<str>,
    pub n: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Settled {
    pub timed_out: bool,
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

impl Session {
    pub(crate) fn new(
        id: String,
        cdp: Cdp,
        context_id: String,
        egress: Arc<Egress>,
        downloads: PathBuf,
        user_agent: String,
        max_tabs: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            cdp,
            context_id,
            egress,
            downloads,
            user_agent,
            max_tabs,
            state: Mutex::new(State {
                goal: String::new(),
                visual: false,
                closed: false,
                last_used: Instant::now(),
                tabs: BTreeMap::new(),
                active: 0,
                next_tab: 0,
                next_doc: 0,
                docs: HashMap::new(),
                sids: HashMap::new(),
                notices: VecDeque::new(),
                net: NetLog::default(),
                dialog: DialogAnswer::Dismiss,
                downloads: HashMap::new(),
            }),
            op: tokio::sync::Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn notice(&self, msg: impl Into<String>) {
        push_notice(&mut self.state.lock(), msg.into());
    }

    pub(crate) fn take_notices(&self) -> Vec<String> {
        self.state.lock().notices.drain(..).collect()
    }

    // ---- target lifecycle (called from the event router, in event order) ----

    pub(crate) fn attach_page(self: &Arc<Self>, sid: Arc<str>, info: &Value) {
        let target = str_of(info, "targetId").to_string();
        let too_many = {
            let mut st = self.state.lock();
            if st.closed || st.tabs.len() >= self.max_tabs {
                push_notice(&mut st, "a new tab was closed: tab limit reached".into());
                true
            } else {
                st.next_tab += 1;
                let id = st.next_tab;
                st.sids.insert(sid.clone(), id);
                st.tabs.insert(
                    id,
                    Tab {
                        sid: sid.clone(),
                        target_id: target.clone(),
                        main_frame: target.clone(),
                        url: str_of(info, "url").to_string(),
                        ready: false,
                        crashed: false,
                        frames: HashMap::from([(
                            target.clone(),
                            Frame {
                                parent: None,
                                sid: sid.clone(),
                                doc: None,
                                order: 0,
                            },
                        )]),
                        loading: false,
                        dom_ready: true,
                        navigations: 0,
                        status: None,
                        inflight: HashMap::new(),
                        last_net: Instant::now(),
                    },
                );
                st.active = id;
                if id > 1 {
                    push_notice(&mut st, format!("a new tab opened: t{id} (now active)"));
                }
                false
            }
        };
        if too_many {
            self.cdp
                .send(None, "Target.closeTarget", json!({ "targetId": target }));
            return;
        }
        let sid2 = sid.clone();
        let c = move |cdp: &Cdp, m: &str, p: Value| cdp.send(Some(&sid2), m, p);
        c(
            &self.cdp,
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        );
        c(
            &self.cdp,
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": true }),
        );
        self.setup_target(sid, true);
    }

    pub(crate) fn attach_child(self: &Arc<Self>, parent: &str, sid: Arc<str>, info: &Value) {
        let kind = str_of(info, "type");
        let tab = self.state.lock().sids.get(parent).copied();
        let Some(tab) = tab else {
            self.cdp
                .send(Some(&sid), "Runtime.runIfWaitingForDebugger", json!({}));
            return;
        };
        self.state.lock().sids.insert(sid.clone(), tab);
        if kind == "iframe" {
            let id = str_of(info, "targetId").to_string();
            let mut st = self.state.lock();
            if let Some(t) = st.tabs.get_mut(&tab) {
                let main = t.main_frame.clone();
                let order = t.frames.len() as u32;
                let f = t.frames.entry(id).or_insert(Frame {
                    parent: Some(main),
                    sid: sid.clone(),
                    doc: None,
                    order,
                });
                f.sid = sid.clone();
                f.doc = None;
            }
            drop(st);
            self.setup_target(sid, true);
        } else {
            self.setup_target(sid, false);
        }
    }

    /// Configures a freshly attached target before letting it run. Commands are
    /// pipelined: the target is paused, so nothing races ahead of them.
    fn setup_target(self: &Arc<Self>, sid: Arc<str>, has_frames: bool) {
        let send = |m: &str, p: Value| self.cdp.send(Some(&sid), m, p);
        send(
            "Network.enable",
            json!({ "maxTotalBufferSize": 32 << 20, "maxResourceBufferSize": 4 << 20 }),
        );
        if has_frames {
            send("Page.enable", json!({}));
            send("DOM.enable", json!({}));
            self.apply_resource_rules(&sid);
        }
        send(
            "Emulation.setUserAgentOverride",
            json!({ "userAgent": self.user_agent }),
        );
        send(
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
        );
        let tree = has_frames.then(|| self.cdp.call(Some(&sid), "Page.getFrameTree", json!({})));
        let run = self
            .cdp
            .call(Some(&sid), "Runtime.runIfWaitingForDebugger", json!({}));
        let this = self.clone();
        tokio::spawn(async move {
            if let Some(tree) = tree
                && let Ok(t) = tree.await
            {
                this.merge_frame_tree(&sid, &t["frameTree"], None);
            }
            let _ = run.await;
            let mut st = this.state.lock();
            if let Some(tab) = st.sids.get(&sid).copied()
                && let Some(t) = st.tabs.get_mut(&tab)
                && t.sid == sid
            {
                t.ready = true;
            }
        });
    }

    /// Images, media and fonts are dropped unless the session needs to look at
    /// the page: they cost most of the bytes and carry nothing we read.
    pub(crate) fn apply_resource_rules(&self, sid: &str) {
        if self.state.lock().visual {
            self.cdp.send(Some(sid), "Fetch.disable", json!({}));
        } else {
            let patterns: Vec<_> = ["Image", "Media", "Font"]
                .iter()
                .map(|t| json!({ "urlPattern": "*", "resourceType": t, "requestStage": "Request" }))
                .collect();
            self.cdp
                .send(Some(sid), "Fetch.enable", json!({ "patterns": patterns }));
        }
    }

    fn merge_frame_tree(&self, sid: &Arc<str>, tree: &Value, parent: Option<&str>) {
        let f = &tree["frame"];
        let id = str_of(f, "id").to_string();
        {
            let mut st = self.state.lock();
            let Some(tab) = st.sids.get(sid).copied() else {
                return;
            };
            let Some(t) = st.tabs.get_mut(&tab) else {
                return;
            };
            let order = t.frames.len() as u32;
            let parent = parent
                .map(str::to_string)
                .or_else(|| f["parentId"].as_str().map(str::to_string));
            t.frames.entry(id.clone()).or_insert(Frame {
                parent,
                sid: sid.clone(),
                doc: None,
                order,
            });
        }
        for child in tree["childFrames"].as_array().into_iter().flatten() {
            self.merge_frame_tree(sid, child, Some(&id));
        }
    }

    pub(crate) fn detach(&self, sid: &str) {
        let mut st = self.state.lock();
        let Some(tab) = st.sids.remove(sid) else {
            return;
        };
        let is_page = st.tabs.get(&tab).is_some_and(|t| &*t.sid == sid);
        if is_page {
            st.tabs.remove(&tab);
            st.sids.retain(|_, t| *t != tab);
            if st.active == tab {
                st.active = st.tabs.keys().next_back().copied().unwrap_or(0);
            }
            if !st.closed {
                let active = st.active;
                push_notice(
                    &mut st,
                    if active == 0 {
                        format!("tab t{tab} closed; no tabs remain")
                    } else {
                        format!("tab t{tab} closed; active tab is now t{active}")
                    },
                );
            }
        } else if let Some(t) = st.tabs.get_mut(&tab) {
            t.inflight.retain(|(s, _), _| &**s != sid);
            let page = t.sid.clone();
            // The frame may live on in the parent process; a frameNavigated will
            // follow if so.
            for f in t.frames.values_mut().filter(|f| &*f.sid == sid) {
                f.sid = page.clone();
                f.doc = None;
            }
        }
    }

    pub(crate) fn on_event(self: &Arc<Self>, sid: &Arc<str>, method: &str, p: &Value) {
        // Answered without touching state: these block the page until replied to.
        if method == "Fetch.requestPaused" {
            self.cdp.send(
                Some(sid),
                "Fetch.failRequest",
                json!({ "requestId": p["requestId"], "errorReason": "BlockedByClient" }),
            );
            return;
        }

        let mut guard = self.state.lock();
        let st = &mut *guard;
        let Some(&tab_id) = st.sids.get(sid) else {
            return;
        };
        let Some(tab) = st.tabs.get_mut(&tab_id) else {
            return;
        };
        match method {
            "Page.frameAttached" => {
                let order = tab.frames.len() as u32;
                tab.frames
                    .entry(str_of(p, "frameId").to_string())
                    .or_insert(Frame {
                        parent: p["parentFrameId"].as_str().map(str::to_string),
                        sid: sid.clone(),
                        doc: None,
                        order,
                    });
            }
            "Page.frameDetached" if p["reason"] != "swap" => {
                let gone = str_of(p, "frameId");
                tab.frames.remove(gone);
                tab.frames.retain(|_, f| f.parent.as_deref() != Some(gone));
            }
            "Page.frameNavigated" => {
                let f = &p["frame"];
                let id = str_of(f, "id").to_string();
                let parent = f["parentId"].as_str().map(str::to_string);
                if parent.is_none() && *sid == tab.sid {
                    tab.main_frame = id.clone();
                    tab.navigations += 1;
                    tab.url = format!("{}{}", str_of(f, "url"), str_of(f, "urlFragment"));
                    tab.dom_ready = false;
                    tab.loading = true;
                    tab.frames.clear();
                }
                let order = tab.frames.len() as u32;
                let entry = tab.frames.entry(id).or_insert(Frame {
                    parent: parent.clone(),
                    sid: sid.clone(),
                    doc: None,
                    order,
                });
                entry.sid = sid.clone();
                entry.doc = None;
                if parent.is_some() {
                    entry.parent = parent;
                }
            }
            "Page.navigatedWithinDocument" if p["frameId"] == tab.main_frame.as_str() => {
                tab.url = str_of(p, "url").to_string();
            }
            "Page.frameStartedLoading" if p["frameId"] == tab.main_frame.as_str() => {
                tab.loading = true;
                tab.dom_ready = false;
            }
            "Page.frameStoppedLoading" if p["frameId"] == tab.main_frame.as_str() => {
                tab.loading = false;
                tab.dom_ready = true;
            }
            "Page.domContentEventFired" if *sid == tab.sid => tab.dom_ready = true,
            "Page.javascriptDialogOpening" => {
                let kind = str_of(p, "type").to_string();
                let answer = match kind.as_str() {
                    "alert" | "beforeunload" => DialogAnswer::Accept(None),
                    _ => std::mem::take(&mut st.dialog),
                };
                let (accept, text) = match answer {
                    DialogAnswer::Accept(t) => (true, t),
                    DialogAnswer::Dismiss => (false, None),
                };
                let mut msg = format!(
                    "{kind} dialog {}: {:?}",
                    if accept { "accepted" } else { "dismissed" },
                    clip(str_of(p, "message"), 300)
                );
                if !accept {
                    msg.push_str(" (repeat the step with dialog=\"accept\" to accept it)");
                }
                push_notice(st, msg);
                let mut reply = json!({ "accept": accept });
                if let Some(t) = text {
                    reply["promptText"] = t.into();
                }
                self.cdp
                    .send(Some(sid), "Page.handleJavaScriptDialog", reply);
            }
            "Page.fileChooserOpened" => {
                push_notice(
                    st,
                    "the page asked for a file; uploads are not available".into(),
                );
            }
            "Inspector.targetCrashed" => {
                tab.crashed = true;
                push_notice(st, format!("tab t{tab_id} crashed"));
            }
            "Network.requestWillBeSent" => {
                let kind = str_of(p, "type");
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                if matches!(kind, "Document" | "XHR" | "Fetch" | "Script" | "Stylesheet") {
                    tab.last_net = Instant::now();
                    tab.inflight.insert(key.clone(), Instant::now());
                }
                if matches!(kind, "XHR" | "Fetch") {
                    st.net.started(
                        key,
                        PendingRequest {
                            tab: tab_id,
                            method: str_of(&p["request"], "method").to_string(),
                            url: str_of(&p["request"], "url").to_string(),
                            status: 0,
                            json: false,
                        },
                    );
                }
            }
            "Network.responseReceived" => {
                let r = &p["response"];
                let status = r["status"].as_u64().unwrap_or(0) as u16;
                if p["type"] == "Document" && p["frameId"] == tab.main_frame.as_str() {
                    tab.status = Some(status);
                }
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                st.net.responded(&key, status, str_of(r, "mimeType"));
            }
            "Network.loadingFinished" => {
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                if tab.inflight.remove(&key).is_some() {
                    tab.last_net = Instant::now();
                }
                if let Some(req) = st.net.finished(&key) {
                    let size = p["encodedDataLength"].as_f64().unwrap_or(0.0) as u64;
                    if size > MAX_BODY {
                        st.net.push(req, size, None);
                    } else {
                        self.capture_body(key, req, size);
                    }
                }
            }
            "Network.loadingFailed" => {
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                if tab.inflight.remove(&key).is_some() {
                    tab.last_net = Instant::now();
                }
                st.net.forget(&key);
            }
            _ => {}
        }
    }

    fn capture_body(self: &Arc<Self>, key: RequestKey, req: PendingRequest, size: u64) {
        let call = self.cdp.call(
            Some(&key.0),
            "Network.getResponseBody",
            json!({ "requestId": key.1 }),
        );
        let this = Arc::downgrade(self);
        tokio::spawn(async move {
            let body = call.await.ok().and_then(|mut r| {
                let text = match r["body"].take() {
                    Value::String(s) => s,
                    _ => return None,
                };
                if r["base64Encoded"] == true {
                    let raw = base64::engine::general_purpose::STANDARD
                        .decode(text)
                        .ok()?;
                    String::from_utf8(raw).ok()
                } else {
                    Some(text)
                }
            });
            if let Some(s) = this.upgrade() {
                let body = body.filter(|b| b.len() as u64 <= MAX_BODY);
                s.state.lock().net.push(req, size, body);
            }
        });
    }

    pub(crate) fn owns_frame(&self, frame_id: &str) -> bool {
        self.state
            .lock()
            .tabs
            .values()
            .any(|t| t.frames.contains_key(frame_id))
    }

    pub(crate) fn download_started(&self, guid: &str, name: &str) {
        let name = safe_filename(name);
        let mut st = self.state.lock();
        push_notice(&mut st, format!("download started: {name:?}"));
        st.downloads.insert(guid.to_string(), name);
    }

    /// Returns true when the download belonged to this session.
    pub(crate) fn download_progress(&self, guid: &str, state: &str) -> bool {
        if state == "inProgress" {
            return self.state.lock().downloads.contains_key(guid);
        }
        let Some(name) = self.state.lock().downloads.remove(guid) else {
            return false;
        };
        if state != "completed" {
            self.notice(format!("download failed: {name:?}"));
            return true;
        }
        let from = self.downloads.join(guid);
        let to = unique_path(&self.downloads, &name);
        match std::fs::rename(&from, &to) {
            Ok(()) => self.notice(format!("download finished: {}", to.display())),
            Err(e) => self.notice(format!("download finished but could not be saved: {e}")),
        }
        true
    }

    // ---- queries ----

    pub(crate) fn active_tab(&self) -> Result<u32> {
        let mut st = self.state.lock();
        st.last_used = Instant::now();
        if st.closed {
            return Err(Error::new(Code::SessionNotFound, "session is closed"));
        }
        if self.cdp.is_closed() {
            return Err(Error::new(Code::BrowserGone, "the browser exited")
                .hint("open a new session; the browser restarts automatically"));
        }
        let id = st.active;
        match st.tabs.get(&id) {
            None => Err(Error::new(Code::TabNotFound, "the session has no open tab")
                .hint("use the navigate action to open one")),
            Some(t) if t.crashed => {
                Err(Error::new(Code::PageCrashed, "the page crashed")
                    .hint("navigate again to recover"))
            }
            Some(_) => Ok(id),
        }
    }

    pub(crate) fn tab_sid(&self, tab: u32) -> Result<Arc<str>> {
        self.with_tab(tab, |t| t.sid.clone())
    }

    pub(crate) fn with_tab<R>(&self, tab: u32, f: impl FnOnce(&mut Tab) -> R) -> Result<R> {
        let mut st = self.state.lock();
        st.tabs
            .get_mut(&tab)
            .map(f)
            .ok_or_else(|| Error::new(Code::TabNotFound, format!("tab t{tab} is gone")))
    }

    /// Creates a tab and waits until it is configured.
    pub(crate) async fn new_tab(&self) -> Result<u32> {
        let r = self
            .cdp
            .call(
                None,
                "Target.createTarget",
                json!({ "url": "about:blank", "browserContextId": self.context_id }),
            )
            .await?;
        let target = str_of(&r, "targetId").to_string();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            {
                let st = self.state.lock();
                if let Some((id, _)) = st
                    .tabs
                    .iter()
                    .find(|(_, t)| t.target_id == target && t.ready)
                {
                    return Ok(*id);
                }
            }
            if Instant::now() > deadline {
                return Err(Error::new(Code::Timeout, "the new tab never became ready"));
            }
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
    }

    // ---- page access ----

    /// Makes sure our library runs in `frame`, returning its (ordinal, context).
    async fn ensure_world(&self, tab: u32, frame: &str) -> Result<(u32, i64), CdpError> {
        let (sid, doc) = {
            let st = self.state.lock();
            let f = st
                .tabs
                .get(&tab)
                .and_then(|t| t.frames.get(frame))
                .ok_or_else(|| lost("No frame"))?;
            (f.sid.clone(), f.doc)
        };
        if let Some(d) = doc {
            return Ok(d);
        }
        let r = self
            .cdp
            .call(
                Some(&sid),
                "Page.createIsolatedWorld",
                json!({ "frameId": frame, "worldName": WORLD }),
            )
            .await?;
        let ctx = r["executionContextId"].as_i64().unwrap_or(0);
        let ordinal = {
            let mut st = self.state.lock();
            st.next_doc += 1;
            st.next_doc
        };
        let got = self
            .eval_in(&sid, ctx, &format!("({INJECT})({ordinal})"))
            .await?
            .as_u64()
            .unwrap_or(ordinal as u64) as u32;
        let mut st = self.state.lock();
        st.docs.insert(got, frame.to_string());
        if let Some(f) = st.tabs.get_mut(&tab).and_then(|t| t.frames.get_mut(frame))
            && f.sid == sid
        {
            f.doc = Some((got, ctx));
        }
        Ok((got, ctx))
    }

    async fn eval_in(&self, sid: &str, ctx: i64, expr: &str) -> Result<Value, CdpError> {
        let mut r = self
            .cdp
            .call(
                Some(sid),
                "Runtime.evaluate",
                json!({
                    "expression": expr,
                    "contextId": ctx,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
            )
            .await?;
        if let Some(ex) = r.get("exceptionDetails") {
            let msg = ex["exception"]["description"]
                .as_str()
                .or(ex["text"].as_str())
                .unwrap_or("exception");
            return Err(CdpError::Protocol {
                method: "page library".into(),
                code: 0,
                message: clip(msg, 300),
            });
        }
        Ok(r["result"]["value"].take())
    }

    /// Evaluates `__airlock.<call>` in a frame, surviving navigations underneath.
    pub(crate) async fn page_call(&self, tab: u32, frame: &str, call: &str) -> Result<Value> {
        let mut attempt = 0;
        loop {
            let res = async {
                let (_, ctx) = self.ensure_world(tab, frame).await?;
                let sid = {
                    let st = self.state.lock();
                    st.tabs
                        .get(&tab)
                        .and_then(|t| t.frames.get(frame))
                        .map(|f| f.sid.clone())
                        .ok_or_else(|| lost("No frame"))?
                };
                self.eval_in(&sid, ctx, &format!("__airlock.{call}")).await
            }
            .await;
            match res {
                Err(e) if e.is_context_lost() && attempt < 5 => {
                    attempt += 1;
                    let _ = self.with_tab(tab, |t| {
                        if let Some(f) = t.frames.get_mut(frame) {
                            f.doc = None;
                        }
                    });
                    tokio::time::sleep(Duration::from_millis(20 * attempt)).await;
                }
                other => return Ok(other?),
            }
        }
    }

    /// Parses `3e12` and finds the live frame whose document issued it.
    pub(crate) async fn resolve_ref(&self, tab: u32, r: &str) -> Result<FrameRef> {
        let parsed = r
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split_once('e')
            .and_then(|(d, n)| Some((d.parse::<u32>().ok()?, n.parse::<u32>().ok()?)));
        let Some((doc, n)) = parsed else {
            return Err(Error::bad(format!("{r:?} is not an element ref"))
                .hint("refs look like 3e12 and come from observe or act output"));
        };
        let stale = || {
            Error::new(
                Code::StaleRef,
                format!("{r} belongs to a page that is gone"),
            )
            .hint("use refs from the latest page content")
        };
        let frame = {
            let st = self.state.lock();
            let frame = st.docs.get(&doc).cloned().ok_or_else(stale)?;
            let t = st
                .tabs
                .get(&tab)
                .ok_or_else(|| Error::new(Code::TabNotFound, "tab is gone"))?;
            if !t.frames.contains_key(&frame) {
                return Err(stale());
            }
            frame
        };
        let (current, _) = self.ensure_world(tab, &frame).await?;
        if current != doc {
            return Err(stale());
        }
        let sid = self
            .with_tab(tab, |t| t.frames.get(&frame).map(|f| f.sid.clone()))?
            .ok_or_else(stale)?;
        Ok(FrameRef { frame, sid, n })
    }

    /// Top-left of a frame in main viewport coordinates.
    pub(crate) async fn frame_offset(&self, tab: u32, frame: &str) -> Result<(f64, f64)> {
        let (mut x, mut y) = (0.0, 0.0);
        let mut cur = frame.to_string();
        for _ in 0..16 {
            let owner = self.with_tab(tab, |t| {
                let f = t.frames.get(&cur)?;
                let parent_id = f.parent.clone()?;
                let parent = t.frames.get(&parent_id)?;
                let sid = parent.sid.clone();
                // Quads are relative to the topmost frame of the parent's process.
                let mut root = parent_id;
                while let Some(up) = t.frames.get(&root).and_then(|f| f.parent.clone()) {
                    match t.frames.get(&up) {
                        Some(u) if u.sid == sid => root = up,
                        _ => break,
                    }
                }
                Some((sid, root))
            })?;
            let Some((sid, root)) = owner else {
                return Ok((x, y));
            };
            let b = self.frame_box(&sid, &cur).await?;
            x += b.0;
            y += b.1;
            cur = root;
        }
        Ok((x, y))
    }

    /// Content box (x, y, w, h) of the element hosting `frame`.
    async fn frame_box(&self, parent_sid: &str, frame: &str) -> Result<(f64, f64, f64, f64)> {
        let owner = self
            .cdp
            .call(
                Some(parent_sid),
                "DOM.getFrameOwner",
                json!({ "frameId": frame }),
            )
            .await?;
        let m = self
            .cdp
            .call(
                Some(parent_sid),
                "DOM.getBoxModel",
                json!({ "backendNodeId": owner["backendNodeId"] }),
            )
            .await?;
        let q = |i: usize| m["model"]["content"][i].as_f64().unwrap_or(0.0);
        Ok((q(0), q(1), q(2) - q(0), q(5) - q(1)))
    }

    /// Reads every visible frame of a tab.
    pub(crate) async fn read_page(&self, tab: u32) -> Result<PageView> {
        let (main, children) = self.with_tab(tab, |t| {
            let main = t.main_frame.clone();
            let mut kids: Vec<_> = t
                .frames
                .iter()
                .filter(|(id, _)| **id != main)
                .filter_map(|(id, f)| {
                    let parent = f.parent.as_ref()?;
                    let psid = t.frames.get(parent)?.sid.clone();
                    Some((f.order, id.clone(), psid))
                })
                .collect();
            kids.sort();
            kids.truncate(20);
            (main, kids)
        })?;

        let snap = |frame: String| async move {
            let v = self.page_call(tab, &frame, "snap()").await?;
            serde_json::from_value::<FrameSnap>(v)
                .map_err(|e| Error::new(Code::Internal, format!("snapshot: {e}")))
        };
        let kids = join_all(children.into_iter().map(|(_, id, psid)| async move {
            // Hidden and pixel-sized frames are trackers or bait, not content.
            let (_, _, w, h) = self.frame_box(&psid, &id).await.ok()?;
            if w < 20.0 || h < 20.0 {
                return None;
            }
            tokio::time::timeout(Duration::from_secs(3), snap(id))
                .await
                .ok()?
                .ok()
        }));
        let (main, kids) = tokio::join!(snap(main), kids);
        let main = main?;
        let mut view = PageView {
            url: main.url,
            title: main.title,
            focused: main.focused,
            scroll: main.scroll,
            lines: main.lines,
            truncated: main.truncated,
        };
        for k in kids.into_iter().flatten().filter(|k| !k.lines.is_empty()) {
            view.lines
                .push(format!("--- iframe {:?} {}", k.title, strip_query(&k.url)));
            view.lines.extend(k.lines);
            view.truncated |= k.truncated;
            if k.focused.is_some() {
                view.focused = k.focused;
            }
        }
        Ok(view)
    }

    /// Waits until the page has reacted: navigation finished, requests answered,
    /// DOM quiet. Returns as soon as that holds.
    pub(crate) async fn settle(&self, tab: u32, cap: Duration) -> Settled {
        const TICK: Duration = Duration::from_millis(12);
        const NET_QUIET: Duration = Duration::from_millis(60);
        const DOM_QUIET_MS: f64 = 60.0;
        let start = Instant::now();
        let mut dom_since: Option<Instant> = None;
        // Give handlers a moment to start a request or a navigation.
        tokio::time::sleep(Duration::from_millis(25)).await;
        loop {
            if start.elapsed() > cap {
                return Settled { timed_out: true };
            }
            enum S {
                Gone,
                Busy,
                Quiet(String),
            }
            let s = {
                let mut st = self.state.lock();
                match st.tabs.get_mut(&tab) {
                    None => S::Gone,
                    Some(t) if t.crashed || !t.ready && start.elapsed() > cap => S::Gone,
                    Some(t) => {
                        // Long polls and streams must not hold the page hostage.
                        let patience = if t.dom_ready {
                            Duration::from_secs(3)
                        } else {
                            Duration::from_secs(15)
                        };
                        t.inflight.retain(|_, at| at.elapsed() < patience);
                        if !t.ready
                            || !t.dom_ready
                            || !t.inflight.is_empty()
                            || t.last_net.elapsed() < NET_QUIET
                        {
                            S::Busy
                        } else {
                            S::Quiet(t.main_frame.clone())
                        }
                    }
                }
            };
            match s {
                S::Gone => return Settled { timed_out: false },
                S::Busy => dom_since = None,
                S::Quiet(main) => {
                    let since = *dom_since.get_or_insert_with(Instant::now);
                    // Tickers and animations never go quiet; don't insist.
                    if since.elapsed() > Duration::from_millis(500) {
                        return Settled { timed_out: false };
                    }
                    let quiet = self
                        .page_call(tab, &main, "quietFor()")
                        .await
                        .ok()
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    if quiet >= DOM_QUIET_MS {
                        return Settled { timed_out: false };
                    }
                }
            }
            tokio::time::sleep(TICK).await;
        }
    }

    /// Hosts the egress guard refused, phrased for the agent.
    pub(crate) fn blocked_reason(&self, url: &str) -> Option<(String, Denial)> {
        let host = url::Url::parse(url).ok()?.host_str()?.to_string();
        self.egress.denial_for(&host).map(|d| (host, d))
    }
}

fn push_notice(st: &mut State, msg: String) {
    if st.notices.len() >= 30 {
        st.notices.pop_front();
    }
    st.notices.push_back(msg);
}

fn lost(msg: &str) -> CdpError {
    CdpError::Protocol {
        method: "frame lookup".into(),
        code: 0,
        message: msg.into(),
    }
}

/// Query strings carry tokens more often than meaning.
pub(crate) fn strip_query(url: &str) -> String {
    match url.find(['?', '#']) {
        Some(i) => format!("{}…", &url[..=i]),
        None => url.to_string(),
    }
}

/// Reduces a server-supplied name to something safe to create on any OS.
fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut s: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(120)
        .collect();
    s = s.trim_matches([' ', '.']).to_string();
    let stem = s.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if s.is_empty() || reserved {
        s = format!("download_{s}");
    }
    s
}

fn unique_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .expect("unbounded")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_cannot_escape_or_hit_devices() {
        assert_eq!(safe_filename("../../evil.exe"), "evil.exe");
        assert_eq!(safe_filename("a\\b\\c.txt"), "c.txt");
        assert_eq!(safe_filename("x:y?.csv"), "x_y_.csv");
        assert_eq!(safe_filename("con.txt"), "download_con.txt");
        assert_eq!(safe_filename("COM1"), "download_COM1");
        assert_eq!(safe_filename(".."), "download_");
        assert_eq!(safe_filename("report.pdf. "), "report.pdf");
    }

    #[test]
    fn queries_are_dropped() {
        assert_eq!(strip_query("https://a.b/c?token=x"), "https://a.b/c?…");
        assert_eq!(strip_query("https://a.b/c"), "https://a.b/c");
    }
}
