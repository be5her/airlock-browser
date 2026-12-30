//! One isolated browsing session: a browser context, its tabs, and the state we
//! mirror from browser events.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use airlock_cdp::{Cdp, CdpError};
use base64::Engine as _;
use futures_util::future::join_all;
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, oneshot};

use crate::account::Binding;
use crate::approvals::{Approvals, Outcome, PageSays, Question};
use crate::config::EngineConfig;
use crate::control::{Control, OpenDialog};
use crate::egress::{Denial, Egress};
use crate::error::{Code, Error, Result};
use crate::guard::{self, Kind};
use crate::history::{Event, Log};
use crate::network::{MAX_BODY, NetLog, PendingRequest, RequestKey, shape};
use crate::redact;
use crate::snapshot::{FrameSnap, PageView, clip};
use crate::timing::{self, Reasons, Why, timed};

const INJECT: &str = include_str!("inject.js");
const WATCH: &str = include_str!("watch.js");
/// How long a request or a dialog waits for the user.
pub(crate) const HELD: Duration = Duration::from_secs(5 * 60);
const MAIN_WORLD: &str = include_str!("main_world.js");
const WORLD: &str = "airlock";
pub(crate) const MAX_DOWNLOADS: u32 = 10;
const MAX_DOWNLOAD_BYTES: u64 = 2 << 30;

pub struct Session {
    pub id: String,
    pub(crate) cdp: Cdp,
    pub(crate) context_id: String,
    pub(crate) egress: Egress,
    pub(crate) downloads: PathBuf,
    max_tabs: usize,
    pub(crate) interactive: bool,
    pub(crate) approvals: Arc<Approvals>,
    /// How long a call waits for the user.
    pub(crate) patience: Mutex<Duration>,
    /// How closely the agent is watched at least. Set once, before first use.
    pub(crate) limit: OnceLock<airlock_vault::Guard>,
    /// The account this session is signed in with. Set once, before first use.
    pub(crate) account: OnceLock<Binding>,
    pub(crate) log: OnceLock<Log>,
    pub(crate) state: Mutex<State>,
    /// Serialises agent operations; holds what the agent last saw of each tab.
    pub(crate) op: tokio::sync::Mutex<HashMap<u32, PageView>>,
    /// Told when the browser reported something about a tab.
    changed: Notify,
}

pub(crate) struct State {
    pub goal: String,
    /// The name of the agent, and the task it is about if that was given in the app.
    pub agent: Option<String>,
    pub task: Option<String>,
    pub visual: bool,
    pub closed: bool,
    /// When an agent got it, in milliseconds since 1970.
    pub started: u64,
    pub last_used: Instant,
    pub tabs: BTreeMap<u32, Tab>,
    /// The tab in use: that of the running call, or what the user looks at.
    pub active: u32,
    /// The tab that the running call named.
    pub named: Option<u32>,
    /// Where calls that name no tab go on, if one that did has left another in use.
    home: Option<u32>,
    /// The tab in which the current step began, or the call before its first. 0 between calls.
    pub at: u32,
    next_tab: u32,
    /// Document tag (the letters of a ref) to frame id.
    docs: HashMap<Arc<str>, String>,
    tags: Tags,
    /// A step is running, so what happens now is probably its doing.
    pub acting: bool,
    /// An `act` is running, also while it waits for the user.
    pub calling: bool,
    /// CDP session to tab, for pages and the frames and workers beneath them.
    sids: HashMap<Arc<str>, u32>,
    /// Shared workers belong to no tab. This is the one that has started them, and whether its
    /// page did so itself, not a frame in it from elsewhere.
    shared: HashMap<Arc<str>, (u32, bool)>,
    /// All workers that belong to no tab, and where they are from.
    workers: HashMap<Arc<str>, Option<String>>,
    pub notices: VecDeque<Notice>,
    /// JSON bodies being fetched; readers wait for them briefly.
    pub bodies_pending: u32,
    /// Downloads are accepted only while a step that asked for one runs.
    pub download_quota: u32,
    pub net: NetLog,
    /// How to answer the next confirm/prompt dialog.
    pub dialog: DialogAnswer,
    /// Name of each, and the tab it was started in.
    downloads: HashMap<String, (String, u32)>,
    /// Pages whose every request is answered with an empty document.
    blank: HashSet<Arc<str>>,
    /// Host outside the account's sites that a page last tried to open.
    pub blocked_host: Option<String>,
    /// Address of a helper page we are about to open, and who waits for it.
    helper: Option<(String, oneshot::Sender<Arc<str>>)>,
    pub consent: Consent,
    pub control: Control,
    /// Files for the next file chooser of a tab, and their copies for as long as pages may
    /// read them.
    pub chooser: Option<(u32, Vec<PathBuf>)>,
    pub uploads: Vec<tempfile::TempDir>,
}

impl State {
    /// Whether the session or the person steering it needs to see pictures.
    fn shows_images(&self) -> bool {
        self.visual || self.control.user
    }

    /// The active tab as far as agents are concerned: where a call goes that names none.
    pub fn home(&self) -> u32 {
        let last = || self.tabs.keys().next_back().copied().unwrap_or(0);
        match self.home {
            Some(t) if self.tabs.contains_key(&t) => t,
            Some(_) => last(),
            None => self.active,
        }
    }

    /// Turns to the tab that the running call is about, which leaves that of all others as it
    /// is. The user's view is not touched while they are steering. Says whether it was done.
    pub fn turn_to_named(&mut self) -> bool {
        if self.control.user {
            return false;
        }
        let home = self.home();
        self.home = self.named.map(|_| home);
        self.active = match self.named {
            Some(t) if self.tabs.contains_key(&t) => t,
            Some(_) => 0,
            None => home,
        };
        true
    }

    /// The user gave the page back. A running call goes on where it was, whichever tab they have
    /// looked at meanwhile. Only if it has asked them to do something and named no tab, it goes on
    /// where they have ended up, since that may be what it asked for.
    pub fn resume(&mut self) {
        let left = self.control.left.take();
        let asked = self.control.asked.take();
        // The same if it could not wait for them any longer.
        if asked.is_some() && self.control.asked_home && (!self.calling || self.named.is_some()) {
            self.home = self.calling.then_some(self.active);
        }
        if !self.calling {
            return;
        }
        self.turn_to_named();
        if (self.named.is_some() || self.acting)
            && let Some(t) = left.filter(|t| self.tabs.contains_key(t))
        {
            self.active = t;
        }
    }

    /// The tab that the running call is about, also while the user looks at another.
    pub fn in_use(&self) -> u32 {
        if !self.control.user {
            return self.active;
        }
        let own = self.control.left.or(self.named);
        own.unwrap_or_else(|| self.home())
    }

    /// Whether two tabs belong together: one is the other, or has opened it. Pages work with the
    /// windows they open, and so does whoever works in them.
    fn related(&self, a: u32, b: u32) -> bool {
        let opener = |t: u32| self.tabs.get(&t).and_then(|t| t.opener);
        a == b || opener(a) == Some(b) || opener(b) == Some(a)
    }

    /// Whether what a tab does can be the doing of the running call. Of 0 it is not known.
    pub fn its(&self, tab: u32) -> bool {
        tab == 0 || self.related(tab, self.at) || self.related(tab, self.in_use())
    }

    /// The tab that a page, frame or worker works for. 0 if it is not known.
    ///
    /// Several tabs can use one shared worker, and nothing tells for which it does something. So
    /// it is taken to work for the running call if that is in a tab that can use it.
    fn source(&self, sid: &str) -> u32 {
        if let Some(t) = self.sids.get(sid) {
            return *t;
        }
        let Some((starter, own)) = self.shared.get(sid) else {
            return 0;
        };
        let mut can = [self.at, *starter]
            .into_iter()
            .chain(self.tabs.keys().copied());
        // One that a frame of another site has started is used by no other tab.
        let found = can.find(|t| *own && self.shows(*t, sid));
        let starter = Some(*starter).filter(|t| self.tabs.contains_key(t));
        found.or(starter).unwrap_or(0)
    }

    /// Whether a tab shows a page from where a worker is. Only such pages can use it.
    fn shows(&self, tab: u32, worker: &str) -> bool {
        let page = self.tabs.get(&tab).and_then(|t| origin(&t.url));
        page.is_some() && self.workers.get(worker) == Some(&page)
    }

    /// Whether what the user has allowed for the running call is for this page, frame or worker.
    /// Of a worker without a tab that takes a page it can work for.
    fn allows(&self, sid: &str) -> bool {
        match self.source(sid) {
            0 => {
                let mut tabs = self.tabs.keys();
                tabs.any(|t| self.its(*t) && self.shows(*t, sid))
            }
            t => self.its(t),
        }
    }

    /// Whether a dialog that belongs to the running call waits for the user.
    pub fn dialog_waits(&self) -> bool {
        self.consent.asking.iter().any(|t| self.its(*t))
    }

    /// What waits for the user in the tabs of the running call, if anything: the last of it.
    pub fn held(&self) -> Option<&str> {
        let held = self.consent.held.iter().rev();
        let mut own = held.filter(|(t, _)| self.its(*t));
        own.next().map(|(_, what)| what.as_str())
    }

    /// Whether something that a tab has started waits for the user.
    fn waits(&self, tab: u32) -> bool {
        let mut held = self.consent.held.iter();
        held.any(|(t, _)| *t == 0 || self.related(*t, tab))
    }

    /// The call is over. What it had in use stays in view until the next one.
    pub fn leave_named(&mut self) {
        self.calling = false;
        self.at = 0;
        self.control.left = None;
        self.named = None;
        if self.active == 0 {
            self.active = self.home();
        }
    }

    /// Puts the tab in view that the user is asked to do something in.
    pub fn show_asked(&mut self) {
        if let Some(t) = self.control.asked.filter(|t| self.tabs.contains_key(t))
            && t != self.active
        {
            self.home = Some(self.home());
            self.active = t;
        }
    }
}

/// What the user has agreed to, as far as the current step is concerned.
#[derive(Default)]
pub(crate) struct Consent {
    /// What was agreed to for this step. It covers requests of the same kind.
    granted: Vec<Kind>,
    /// Kind and tab of a step that was agreed to and has made no request yet. Some
    /// programs send only after a while, so that one can undo it.
    late: Option<(Kind, u32, Instant)>,
    /// Counts steps.
    serial: u64,
    /// Requests and dialogs stopped until the user answers: the tab of each, and what it is.
    held: Vec<(u32, String)>,
    /// How many of them the user has answered.
    pub answers: u64,
    /// Digests of requests the user did not agree to.
    denied: HashSet<[u8; 32]>,
    /// Tab in which the stored login is being entered right now.
    pub signing_in: Option<u32>,
    /// Tabs with a dialog that is open for as long as the user is being asked.
    pub asking: Vec<u32>,
    /// Ordinary changes are asked about one after the other, but only those of one tab, or
    /// those that the steps of a call in it have led to.
    turns: HashMap<u32, Arc<tokio::sync::Mutex<()>>>,
    /// Why a dialog was turned down.
    pub refused: Option<Error>,
    /// The user did not agree to an ordinary change in this step.
    declined: bool,
    /// When the agent last did something.
    last_step: Option<Instant>,
    /// When the current tool call has to return, answered or not.
    pub until: Option<Instant>,
}

impl Consent {
    const LATE: Duration = Duration::from_secs(60);
    /// Requests one session can have waiting for the user.
    const MOST: usize = 16;

    /// Starts a step. `acts` is false for those that only look.
    pub fn begin(&mut self, acts: bool) {
        self.granted.clear();
        self.serial += 1;
        self.refused = None;
        self.declined = false;
        if acts {
            // Or what was agreed to for one button would pay for the next.
            self.late = None;
            self.last_step = Some(Instant::now());
        }
    }

    /// How long the current tool call can still wait for the user.
    pub fn patience(&self) -> Duration {
        self.until.map_or(Duration::ZERO, |t| {
            t.saturating_duration_since(Instant::now())
        })
    }

    /// The user agreed to the current step.
    pub fn give(&mut self, kind: Kind, tab: u32) {
        if kind == Kind::Handoff {
            return;
        }
        self.granted.push(kind);
        if !matches!(kind, Kind::Upload | Kind::Change) {
            self.late = Some((kind, tab, Instant::now()));
        }
    }

    /// Whether the current step has been agreed to as this kind of thing. An ordinary
    /// change is part of whatever was agreed to.
    pub fn granted(&self, kind: Kind) -> bool {
        self.granted.contains(&kind) || kind == Kind::Change && !self.granted.is_empty()
    }

    /// Whether a request has been agreed to: any number of the kind while the step
    /// runs, or the one that comes later.
    fn covers(&mut self, kind: Kind, tab: u32, acting: bool) -> bool {
        let late = self
            .late
            .is_some_and(|(k, t, at)| k == kind && t == tab && t != 0 && at.elapsed() < Self::LATE);
        if late {
            self.late = None;
        }
        late || acting && self.granted(kind)
    }
}

/// Something that happened between two looks at the page.
#[derive(Debug, Clone)]
pub(crate) struct Notice {
    /// Where it happened. 0 if that is no matter.
    tab: u32,
    pub text: String,
    /// The page's own words, shown only inside the untrusted block.
    pub page: Option<Said>,
}

/// What a page said when something happened. It is kept whole: which part of it is a secret may
/// be known only later, and half a secret would not be recognized.
#[derive(Debug, Clone)]
pub(crate) enum Said {
    /// What it is about, and an address.
    Address(String, String),
    /// Which kind of dialog, and its text.
    Dialog(String, String),
    File(String),
}

impl Said {
    pub fn told(&self, s: &Session) -> String {
        match self {
            Self::Address(what, url) => format!("{what} {}", s.url(url, 500)),
            Self::Dialog(kind, text) => format!("{kind} dialog said {:?}", s.clip(text, 300)),
            Self::File(name) => format!("file name: {name:?}"),
        }
    }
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
    /// The tab whose page opened it.
    opener: Option<u32>,
    /// Calls have named it, so somebody works in it who is told what happens there.
    pub by_name: bool,
    pub ready: bool,
    pub crashed: bool,
    pub frames: HashMap<String, Frame>,
    /// We asked for a navigation the browser has not reported yet.
    pub expecting: bool,
    pub dom_ready: bool,
    pub navigations: u64,
    pub status: Option<u16>,
    /// The page's main thread stopped answering.
    pub hung: bool,
    /// The page asked for a navigation that has not begun yet.
    going: Option<Instant>,
    /// The page is the answer to a form that was sent.
    pub posted: bool,
    /// Requests that may have carried a form.
    pub posts: u32,
    watch: Watch,
    /// Workers that never stop computing.
    endless: HashSet<Arc<str>>,
}

struct Pending {
    since: Instant,
    depth: u8,
    program: bool,
    /// The document of this frame has arrived in another process. It is done when that
    /// is parsed.
    landed: Option<String>,
    /// It is the script of a worker, which has begun to read it.
    worker: bool,
    /// The user was asked about it, so it can belong to an earlier step than this one.
    asked: bool,
    /// Last time response headers or data arrived.
    fed: Option<Instant>,
}

/// Requests that the current step caused, directly or through one another. Pages
/// poll and stream all the time; waiting for unrelated traffic would never end.
struct Watch {
    since: Instant,
    /// Input is on its way to the page; whatever starts meanwhile is its doing.
    held: bool,
    /// When a watched request last finished, and how deep in the chain it was.
    last_end: Option<(Instant, u8)>,
    max_depth: u8,
    open: HashMap<RequestKey, Pending>,
    /// GET addresses already requested. Asking again is polling.
    polled: HashSet<u64>,
    polled_paths: HashSet<u64>,
}

impl Watch {
    fn new(max_depth: u8) -> Self {
        Self {
            since: Instant::now(),
            held: false,
            last_end: None,
            max_depth,
            open: HashMap::new(),
            polled: HashSet::new(),
            polled_paths: HashSet::new(),
        }
    }

    fn started(
        &mut self,
        key: RequestKey,
        page_loading: bool,
        program: bool,
        method: &str,
        url: &str,
    ) {
        let direct = page_loading || self.held || self.since.elapsed() < Duration::from_millis(150);
        if method == "GET" {
            // A follow-up that only changes the query is a poll with a cache buster.
            let path = url.split('?').next().unwrap_or(url);
            let again = |set: &mut HashSet<u64>, s: &str| {
                let mut h = std::hash::DefaultHasher::new();
                s.hash(&mut h);
                !set.insert(h.finish())
            };
            let (whole, base) = (
                again(&mut self.polled, url),
                again(&mut self.polled_paths, path),
            );
            if whole || base && !direct {
                return;
            }
        }
        let within = |(k, p): (&RequestKey, &Pending)| {
            ((p.landed.is_some() || p.worker) && k.0 == key.0).then_some(p.depth)
        };
        let frame = self.open.iter().find_map(within);
        let depth = match self.last_end {
            _ if direct => 0,
            _ if frame.is_some() => frame.unwrap_or_default(),
            Some((at, depth)) if at.elapsed() < Duration::from_millis(100) => depth + 1,
            _ => return,
        };
        if depth <= self.max_depth {
            let since = Instant::now();
            let fed = None;
            let p = Pending {
                since,
                depth,
                program,
                landed: None,
                worker: false,
                asked: false,
                fed,
            };
            self.open.insert(key, p);
        }
    }

    /// The document of a frame arrived in the process with session `sid`. The end of its
    /// request is not reported if that is not the one that asked for it.
    fn landed(&mut self, sid: &Arc<str>, frame: &str, request: &str) {
        let key = self.open.keys().find(|k| k.1 == request && k.0 != *sid);
        if let Some(key) = key.cloned() {
            let p = self.open.remove(&key);
            let p = p.map(|p| Pending {
                since: Instant::now(),
                landed: Some(frame.to_string()),
                fed: None,
                ..p
            });
            self.open.extend(p.map(|p| ((sid.clone(), key.1), p)));
        }
    }

    /// The document of a frame of `sid` is parsed. Without a frame, it is the topmost one
    /// there, and those inside it have been reported.
    fn parsed(&mut self, sid: &Arc<str>, frame: Option<&str>) {
        let landed = |(k, p): (&RequestKey, &Pending)| {
            let it = p.landed.as_deref();
            (it.is_some() && k.0 == *sid && (frame.is_none() || it == frame)).then(|| k.clone())
        };
        let done: Vec<_> = self.open.iter().filter_map(landed).collect();
        done.iter().for_each(|k| self.ended(k));
    }

    /// The user has answered, which can be many steps after it was made.
    fn released(&mut self, key: RequestKey) {
        let p = Pending {
            since: Instant::now(),
            depth: 0,
            program: false,
            landed: None,
            worker: false,
            asked: true,
            fed: None,
        };
        self.open.insert(key, p);
    }

    /// The script of a worker is asked for by the page, but the rest is reported by the
    /// worker, and what that asks for while it is at it belongs to the step.
    fn answered(&mut self, key: &RequestKey) {
        if self.open.contains_key(key) {
            return;
        }
        let page = self
            .open
            .iter()
            .find(|(k, p)| k.1 == key.1 && p.program && p.landed.is_none());
        let page = page.map(|(k, _)| k.clone());
        if let Some(p) = page.and_then(|k| self.open.remove(&k)) {
            self.open.insert(key.clone(), Pending { worker: true, ..p });
        }
    }

    fn ended(&mut self, key: &RequestKey) {
        if let Some(p) = self.open.remove(key) {
            let now = Instant::now();
            self.last_end = Some((now, p.depth));
        }
    }

    fn fed(&mut self, key: &RequestKey) {
        if let Some(p) = self.open.get_mut(key) {
            p.fed = Some(Instant::now());
        }
    }

    /// Whether anything worth waiting for is still running. Long polls and streams
    /// must not hold the page hostage, and Chrome never reports the end of a response
    /// whose body the page ignores.
    fn busy(&mut self, patience: Duration) -> bool {
        self.open.retain(|k, p| {
            let wait = p.since.elapsed() < patience
                && p.fed.is_none_or(|t| t.elapsed() < Duration::from_secs(1));
            if !wait {
                timing::gave_up(&k.1);
            }
            wait
        });
        !self.open.is_empty()
    }
}

#[derive(Clone)]
pub(crate) struct Frame {
    pub parent: Option<String>,
    pub sid: Arc<str>,
    /// (document tag, execution context)
    pub doc: Option<(Arc<str>, i64)>,
    order: u32,
}

/// A frame resolved from an element ref.
pub(crate) struct FrameRef {
    pub frame: String,
    pub sid: Arc<str>,
    pub n: u32,
}

/// What a tab is doing.
enum Work {
    Gone,
    Busy(Why),
    /// Nothing the browser knows of. The pages of `frames` are to be asked.
    Quiet {
        frames: Vec<String>,
        /// Threads that work for the page.
        workers: Vec<Arc<str>>,
        before: Before,
    },
}

/// Tells whether anything happened in between.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Before {
    navigations: u64,
    last_end: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Settled {
    pub timed_out: bool,
}

/// That tab is not there, but others are.
pub(crate) fn no_tab(st: &State, tab: u32) -> Error {
    let all: Vec<_> = st.tabs.keys().map(|t| format!("t{t}")).collect();
    let what = match tab {
        0 => "the tab of this call is closed".into(),
        _ => format!("no tab t{tab}"),
    };
    Error::new(Code::TabNotFound, what).hint(format!("open tabs: {}", all.join(", ")))
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

impl Tab {
    /// A popup whose first address was refused.
    fn blocked_before_loading(&self) -> bool {
        self.navigations == 0 && matches!(self.url.as_str(), "" | "about:blank")
    }
}

impl State {
    /// A shared worker says something about a request. The page that started it asked for
    /// its script, and waits for what it does.
    fn shared_worker(&mut self, sid: &Arc<str>, method: &str, p: &Value) {
        let key = (sid.clone(), str_of(p, "requestId").to_string());
        if method == "Network.responseReceived" && !self.shared.contains_key(sid) {
            let asked = |t: &Tab| t.watch.open.iter().any(|(k, p)| k.1 == key.1 && p.program);
            let tab = self.tabs.iter().find(|(_, t)| asked(t));
            if let Some(tab) = tab.map(|(id, _)| *id) {
                let own = self.shows(tab, sid);
                self.shared.insert(sid.clone(), (tab, own));
            }
        }
        if method == "Network.requestWillBeSent" {
            let source = self.source(sid);
            if let Some(tab) = self.tabs.get_mut(&source) {
                let (kind, req) = (str_of(p, "type"), &p["request"]);
                let (method, url) = (str_of(req, "method"), str_of(req, "url"));
                tab.watch.started(key, false, kind == "Other", method, url);
            }
            return;
        }
        let starter = self.shared.get(sid).map(|(t, _)| *t);
        if method == "Network.responseReceived"
            && let Some(tab) = starter.and_then(|t| self.tabs.get_mut(&t))
        {
            tab.watch.answered(&key);
        }
        // Whichever tab it was for.
        for tab in self.tabs.values_mut() {
            match method {
                "Network.responseReceived" | "Network.dataReceived" => tab.watch.fed(&key),
                "Network.loadingFinished" | "Network.loadingFailed" => tab.watch.ended(&key),
                _ => {}
            }
        }
        if matches!(method, "Network.loadingFinished" | "Network.loadingFailed") {
            timing::over(&key.1);
        }
    }
}

impl Session {
    pub(crate) fn new(
        id: String,
        cdp: Cdp,
        context_id: String,
        egress: Egress,
        downloads: PathBuf,
        cfg: &EngineConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            cdp,
            context_id,
            egress,
            downloads,
            max_tabs: cfg.max_tabs,
            interactive: cfg.interactive,
            approvals: cfg.approvals.clone(),
            patience: Mutex::new(cfg.patience),
            limit: OnceLock::new(),
            account: OnceLock::new(),
            log: OnceLock::new(),
            state: Mutex::new(State {
                agent: None,
                task: None,
                goal: String::new(),
                visual: cfg.interactive,
                closed: false,
                started: 0,
                last_used: Instant::now(),
                tabs: BTreeMap::new(),
                active: 0,
                named: None,
                home: None,
                at: 0,
                next_tab: 0,
                docs: HashMap::new(),
                tags: Tags::new(),
                acting: false,
                calling: false,
                sids: HashMap::new(),
                shared: HashMap::new(),
                workers: HashMap::new(),
                notices: VecDeque::new(),
                bodies_pending: 0,
                download_quota: 0,
                net: NetLog::default(),
                dialog: DialogAnswer::Dismiss,
                downloads: HashMap::new(),
                blank: HashSet::new(),
                blocked_host: None,
                helper: None,
                consent: Consent::default(),
                control: Control::default(),
                chooser: None,
                uploads: Vec::new(),
            }),
            op: tokio::sync::Mutex::new(HashMap::new()),
            changed: Notify::new(),
        })
    }

    pub(crate) fn notice(&self, msg: impl Into<String>) {
        push_notice(&mut self.state.lock(), 0, msg.into(), None);
    }

    /// What is to be told in a call that shows a tab. What happened in the tabs of others is left
    /// for them.
    pub(crate) fn take_notices(&self, tab: u32, named: Option<u32>) -> Vec<Notice> {
        let st = &mut *self.state.lock();
        let (mut told, mut left) = (Vec::new(), VecDeque::new());
        for mut n in std::mem::take(&mut st.notices) {
            let there = st.tabs.get(&n.tab);
            let near = n.tab == 0 || st.related(n.tab, tab) || named == Some(n.tab);
            if near || named.is_none() && there.is_none_or(|t| !t.by_name) {
                if !near {
                    n.text = format!("in t{}: {}", n.tab, n.text);
                }
                told.push(n);
            } else {
                left.push_back(n);
            }
        }
        st.notices = left;
        told
    }

    // ---- target lifecycle (called from the event router, in event order) ----

    pub(crate) fn attach_page(self: &Arc<Self>, sid: Arc<str>, info: &Value) {
        let target = str_of(info, "targetId").to_string();
        let too_many = {
            let mut st = self.state.lock();
            if let Some((_, ready)) = st.helper.take_if(|(url, _)| *url == str_of(info, "url")) {
                drop(st);
                self.set_blank(&sid, true);
                self.cdp
                    .send(Some(&sid), "Runtime.runIfWaitingForDebugger", json!({}));
                let _ = ready.send(sid);
                return;
            }
            if st.closed || st.tabs.len() >= self.max_tabs {
                push_notice(
                    &mut st,
                    0,
                    "a new tab was closed: tab limit reached".into(),
                    None,
                );
                true
            } else {
                st.next_tab += 1;
                let id = st.next_tab;
                let opener = info["openerId"].as_str().and_then(|o| {
                    let mut tabs = st.tabs.iter();
                    tabs.find(|(_, t)| t.target_id == o)
                });
                let by_name = opener.is_some_and(|(_, t)| t.by_name);
                let opener = opener.map(|(id, _)| *id);
                st.sids.insert(sid.clone(), id);
                st.tabs.insert(
                    id,
                    Tab {
                        sid: sid.clone(),
                        target_id: target.clone(),
                        main_frame: target.clone(),
                        url: str_of(info, "url").to_string(),
                        opener,
                        by_name,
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
                        expecting: false,
                        dom_ready: true,
                        navigations: 0,
                        status: None,
                        hung: false,
                        going: None,
                        posted: false,
                        posts: 0,
                        watch: Watch::new(3),
                        endless: HashSet::new(),
                    },
                );
                // A popup nobody asked for must not hijack what the agent is doing, and neither
                // must one of a tab that somebody else works in.
                let own = opener.is_none_or(|o| o == st.active || o == st.at);
                // Without a tab any will do, but not for a call that has named one.
                let lost = st.active == 0;
                // The user may be looking at another tab. They are left there.
                let apart = st.control.user && st.in_use() != st.active;
                let what = if apart && st.acting && opener == Some(st.in_use()) {
                    st.control.left = Some(id);
                    "this call goes on in it"
                } else if apart && opener.is_some_and(|o| o != st.active) {
                    "use switch_tab to see it, or name it with tab"
                } else if (st.acting || lost) && own || lost && st.named.is_none() {
                    st.active = id;
                    if st.control.user && st.acting && !apart {
                        st.control.left = Some(id);
                    }
                    match st.named {
                        _ if apart => "the user looks at it",
                        Some(_) if st.acting || !st.control.user => {
                            "this call goes on in it; after that, name it with tab"
                        }
                        Some(_) => "the user looks at it",
                        None => "now active",
                    }
                } else {
                    "use switch_tab to see it, or name it with tab"
                };
                if id > 1 {
                    let text = format!("a new tab opened: t{id} ({what})");
                    push_notice(&mut st, id, text, None);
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
        if !self.interactive {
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
        }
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
                // The attaching session's topmost frame; frameAttached usually told
                // us the exact parent already.
                let main = t
                    .frames
                    .iter()
                    .filter(|(_, f)| &*f.sid == parent)
                    .min_by_key(|(_, f)| f.order)
                    .map_or_else(|| t.main_frame.clone(), |(id, _)| id.clone());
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

    /// Service and shared workers belong to the session but to no tab.
    pub(crate) fn attach_worker(self: &Arc<Self>, sid: Arc<str>, info: &Value) {
        let from = origin(str_of(info, "url"));
        self.state.lock().workers.insert(sid.clone(), from);
        self.setup_target(sid, false);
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
            send(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": WATCH, "worldName": WORLD, "runImmediately": true }),
            );
            if !self.interactive {
                send(
                    "Page.addScriptToEvaluateOnNewDocument",
                    json!({ "source": MAIN_WORLD, "runImmediately": true }),
                );
            }
        }
        if has_frames || self.guard().is_some() {
            self.apply_resource_rules(&sid);
        }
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
            drop(st);
            this.changed.notify_waiters();
        });
    }

    /// Images, media and fonts are dropped unless the session needs to look at
    /// the page: they cost most of the bytes and carry nothing we read. Documents
    /// of signed-in sessions are checked against the account's sites.
    pub(crate) fn apply_resource_rules(&self, sid: &str) {
        let mut types = Vec::new();
        if !self.state.lock().shows_images() {
            types.extend(["Image", "Media", "Font"]);
        }
        if self.guard().is_some() {
            // Everything that can change something on a server.
            types.extend(["Document", "XHR", "Fetch", "Ping", "Other"]);
        }
        // Replacing the patterns directly keeps paused requests under control.
        if types.is_empty() {
            self.cdp.send(Some(sid), "Fetch.disable", json!({}));
        } else {
            let patterns: Vec<_> = types
                .iter()
                .map(|t| json!({ "urlPattern": "*", "resourceType": t, "requestStage": "Request" }))
                .collect();
            self.cdp
                .send(Some(sid), "Fetch.enable", json!({ "patterns": patterns }));
        }
    }

    /// How closely the agent is watched: as the account says or as this session was opened
    /// for, whichever is stricter. Sessions with neither have little to lose; there only
    /// payments are asked about.
    pub(crate) fn guard(&self) -> Option<airlock_vault::Guard> {
        if self.interactive {
            return None;
        }
        let own = self.account.get().map(|b| b.guard());
        own.into_iter().chain(self.limit.get().copied()).max()
    }

    /// Whether a host belongs to what the agent works on: the sites of the account, or
    /// without one the site that the tab is on.
    fn own_host(&self, st: &State, tab: u32, host: &str) -> bool {
        match self.pinned() {
            Some(a) => a.covers(host),
            None => {
                let page = st.tabs.get(&tab).and_then(|t| url::Url::parse(&t.url).ok());
                let page = page.as_ref().and_then(|u| u.host_str());
                page.is_some_and(|p| airlock_vault::site_of(p) == airlock_vault::site_of(host))
            }
        }
    }

    /// The account whose sites limit where this session may go.
    pub(crate) fn pinned(&self) -> Option<&airlock_vault::Account> {
        let b = self.account.get().filter(|_| !self.interactive)?;
        Some(b.account())
    }

    /// Answers every request of a page with an empty document, or stops doing so.
    pub(crate) fn set_blank(&self, sid: &Arc<str>, on: bool) {
        let send = |m: &str, p: Value| self.cdp.send(Some(sid), m, p);
        if on {
            self.state.lock().blank.insert(sid.clone());
            send(
                "Fetch.enable",
                json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] }),
            );
        } else {
            self.state.lock().blank.remove(sid);
        }
        // A service worker would answer before we get to.
        send("Network.setBypassServiceWorker", json!({ "bypass": on }));
    }

    /// Opens a page the agent never sees. Close it by its target id.
    pub(crate) async fn open_helper(&self) -> Result<(String, Arc<str>)> {
        // The random part keeps a page from passing its popup off as ours.
        let url = format!("about:blank#airlock-{:032x}", rand::random::<u128>());
        let (tx, rx) = oneshot::channel();
        self.state.lock().helper = Some((url.clone(), tx));
        let opened = async {
            let r = self
                .cdp
                .call(
                    None,
                    "Target.createTarget",
                    json!({ "url": url, "browserContextId": self.context_id, "background": true }),
                )
                .await?;
            let target = str_of(&r, "targetId").to_string();
            match tokio::time::timeout(Duration::from_secs(10), rx).await {
                Ok(Ok(sid)) => Ok((target, sid)),
                _ => {
                    self.cdp
                        .send(None, "Target.closeTarget", json!({ "targetId": target }));
                    Err(Error::new(Code::Timeout, "the helper page never opened"))
                }
            }
        }
        .await;
        self.state.lock().helper = None;
        opened
    }

    /// Decides about a paused request. Returns false to let it continue.
    fn intercept(self: &Arc<Self>, sid: &Arc<str>, p: &Value) -> bool {
        let id = &p["requestId"];
        let fulfill = |code: u16, headers: Value| {
            self.cdp.send(
                Some(sid),
                "Fetch.fulfillRequest",
                json!({ "requestId": id, "responseCode": code, "responseHeaders": headers, "body": "" }),
            );
            true
        };
        let mut st = self.state.lock();
        if st.blank.contains(sid) {
            drop(st);
            return fulfill(
                200,
                json!([{ "name": "Content-Type", "value": "text/html" }]),
            );
        }
        match str_of(p, "resourceType") {
            "Image" | "Media" | "Font" if !st.shows_images() => {
                self.cdp.send(
                    Some(sid),
                    "Fetch.failRequest",
                    json!({ "requestId": id, "errorReason": "BlockedByClient" }),
                );
                true
            }
            "Document" => {
                let Some(account) = self.pinned() else {
                    return self.guard_request(st, sid, p);
                };
                let url = str_of(&p["request"], "url");
                let tab = st.sids.get(sid).copied();
                let frame = str_of(p, "frameId");
                let embedded = tab
                    .and_then(|t| st.tabs.get(&t)?.frames.get(frame))
                    .is_some_and(|f| f.parent.is_some());
                let host = url::Url::parse(url).ok();
                let host = host.as_ref().and_then(|u| u.host_str()).unwrap_or_default();
                if embedded || account.covers(host) {
                    return self.guard_request(st, sid, p);
                }
                st.blocked_host = Some(host.to_string());
                push_notice(
                    &mut st,
                    tab.unwrap_or_default(),
                    format!(
                        "blocked: a page tried to leave the sites of account {:?}; to read it, open a session without an account",
                        account.alias
                    ),
                    Some(Said::Address("blocked address:".into(), url.into())),
                );
                // A popup that was opened for it has nothing to show.
                let target = tab
                    .and_then(|t| st.tabs.get(&t))
                    .filter(|t| t.sid == *sid && t.blocked_before_loading())
                    .map(|t| t.target_id.clone());
                drop(st);
                // "No content" leaves the current page in place.
                fulfill(204, json!([]));
                if let Some(t) = target {
                    self.cdp
                        .send(None, "Target.closeTarget", json!({ "targetId": t }));
                }
                true
            }
            _ => self.guard_request(st, sid, p),
        }
    }

    /// Stops a request that would do something the user has not agreed to. Returns
    /// false when there is no reason to.
    fn guard_request(
        self: &Arc<Self>,
        mut st: parking_lot::MutexGuard<'_, State>,
        sid: &Arc<str>,
        p: &Value,
    ) -> bool {
        use airlock_vault::Guard;
        let Some(mode) = self.guard() else {
            return false;
        };
        // What the user does themselves needs no question.
        if st.control.user && !st.acting {
            return false;
        }
        let r = &p["request"];
        let url = str_of(r, "url");
        let given = str_of(r, "method").to_uppercase();
        let method = r["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .find(|(k, _)| {
                let k = k.to_ascii_lowercase();
                matches!(
                    &*k,
                    "x-http-method-override" | "x-method-override" | "x-http-method"
                )
            })
            .and_then(|(_, v)| v.as_str())
            .map_or(given, str::to_uppercase);
        let body = r["postData"].as_str();
        let verdict = guard::request(&guard::Request {
            method: &method,
            url,
            body,
            opened: p["resourceType"] == "Document",
        });
        let host = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        // A new page counts as part of the one it was opened from, wherever it leads.
        let from = st.source(sid);
        let own = self.own_host(&st, from, &host)
            || self.pinned().is_none() && p["resourceType"] == "Document";
        // An answer is for exactly this request, whatever else goes to the address.
        let mut digest = Sha256::new();
        for part in [&*method, url, body.unwrap_or_default()] {
            digest.update((part.len() as u64).to_le_bytes());
            digest.update(part);
        }
        let digest: [u8; 32] = digest.finalize().into();
        // Pages save and report things by themselves all the time. Only what is
        // sensitive is asked about however long after the agent's last step.
        let agents = st.acting
            || st
                .consent
                .last_step
                .is_some_and(|t| t.elapsed() < Consent::LATE)
            // Pages try again by themselves after a refusal.
            || st.consent.denied.contains(&digest);
        let serious = matches!(
            verdict,
            guard::Write::Sensitive(Kind::Payment | Kind::Delete | Kind::Send | Kind::Grant)
        );
        let asked = || Said::Address(format!("blocked request: {method}"), url.into());
        let tab = st.sids.get(sid).copied().unwrap_or_default();
        if st.consent.signing_in == Some(tab) {
            let gives_away = |b: &Binding| body.is_some_and(|t| b.gives_away(t));
            if !own && self.account.get().is_some_and(gives_away) {
                let what = format!("{method} {}", self.url(url, 200));
                push_notice(
                    &mut st,
                    tab,
                    "blocked: the page tried to send the stored login to another site".into(),
                    Some(asked()),
                );
                drop(st);
                self.log(Event::Blocked {
                    what,
                    why: "it had the stored login in it, for another site".into(),
                });
                self.fail_request(sid, &p["requestId"]);
                return true;
            }
            if own && !serious {
                drop(st);
                if !matches!(verdict, guard::Write::No) {
                    self.log(Event::Passed {
                        kind: None,
                        what: format!("{method} {}", self.url(url, 200)),
                        why: "signing in with the stored login".into(),
                    });
                }
                return false;
            }
        }
        let what = format!("{method} {}", self.url(url, 200));
        let kind = match (verdict, mode) {
            (guard::Write::No, _) => return false,
            (_, Guard::ReadOnly) => None,
            (guard::Write::Sensitive(k), _) => Some(k),
            (guard::Write::Plain, Guard::EveryChange) if agents && own => Some(Kind::Change),
            _ => {
                drop(st);
                if agents && own {
                    self.log(Event::Passed {
                        kind: Some(Kind::Change),
                        what,
                        why: "an ordinary change, which is not asked about here".into(),
                    });
                }
                return false;
            }
        };
        let id = p["requestId"].clone();
        let key = (sid.clone(), str_of(p, "networkId").to_string());
        let Some(kind) = kind else {
            if own && agents {
                push_notice(
                    &mut st,
                    from,
                    format!("blocked a change: {}", self.why_read_only()),
                    Some(asked()),
                );
            }
            drop(st);
            if own && agents {
                self.log(Event::Blocked {
                    what,
                    why: self.why_read_only().into(),
                });
            }
            self.fail_request(sid, &id);
            return true;
        };
        // What the user allowed is for the page the step is in. Those of other tabs, where
        // somebody else may be at work, have to ask for themselves.
        let its = st.allows(sid);
        let acting = st.acting && its;
        // What comes later has to be from the tab itself. Which tab a shared worker works for is
        // only a guess then.
        let covered = st.consent.covers(kind, tab, acting);
        if covered || self.approvals.stands(&self.id, kind, &host) {
            drop(st);
            self.log(Event::Passed {
                kind: Some(kind),
                what,
                why: match covered {
                    true => "part of the step that was allowed",
                    false => "allowed until the session ends",
                }
                .into(),
            });
            return false;
        }
        if st.consent.held.len() >= Consent::MOST {
            push_notice(
                &mut st,
                from,
                "blocked a request: too many are waiting for the user".into(),
                None,
            );
            drop(st);
            self.log(Event::Blocked {
                what,
                why: "too many requests were waiting for an answer".into(),
            });
            self.fail_request(sid, &id);
            return true;
        }
        st.consent.held.push((from, what.clone()));
        let serial = st.consent.serial;
        let turn = match its {
            true if st.at != 0 => st.at,
            true => st.in_use(),
            false => from,
        };
        let turn = st.consent.turns.entry(turn).or_default().clone();
        drop(st);
        let fields = body.map(|b| body_fields(b, |t| self.scrub_all(t)));
        let fields = fields.unwrap_or_default();
        let asked = asked();
        let asks = format!("request {kind:?} {digest:x?}");
        let (this, sid, url) = (self.clone(), sid.clone(), url.to_string());
        tokio::spawn(async move {
            // Ordinary changes come in bunches, and one answer is enough for a bunch.
            let _turn = match kind {
                Kind::Change => tokio::select! {
                    t = turn.lock() => Some(t),
                    () = this.gone(&sid) => return this.answered(from, &(from, what), None),
                },
                _ => None,
            };
            let settled = {
                let st = this.state.lock();
                let same = st.consent.serial == serial;
                (kind == Kind::Change && same && its)
                    .then(|| match st.consent.granted(kind) {
                        true => Some(Outcome::Allowed),
                        false => st.consent.declined.then_some(Outcome::Denied),
                    })
                    .flatten()
            };
            let q = Question {
                kind: Some(kind),
                action: "The page is about to send a request".into(),
                page: PageSays {
                    label: what.clone(),
                    fields,
                    ..Default::default()
                },
                ..this.question(&url)
            };
            // The request itself waits, so there is no hurry.
            let got = match settled {
                Some(o) => o,
                None => match this.ask_for(&sid, q, asks).await {
                    Some(got) => got,
                    None => return this.answered(from, &(from, what), None),
                },
            };
            {
                let mut st = this.state.lock();
                if kind == Kind::Change && its && st.consent.serial == serial {
                    match got {
                        Outcome::Allowed => st.consent.give(kind, from),
                        _ => st.consent.declined = true,
                    }
                }
                if let Some(e) = refusal(got, kind) {
                    if st.consent.denied.len() < 1000 {
                        st.consent.denied.insert(digest);
                    }
                    let text = format!("blocked: {}", e.message);
                    push_notice(&mut st, from, text, Some(asked));
                }
            }
            // First, so that nobody finds the page idle in between.
            this.answered(from, &(from, what), Some(key));
            if got == Outcome::Allowed {
                this.cdp.send(
                    Some(&sid),
                    "Fetch.continueRequest",
                    json!({ "requestId": id }),
                );
            } else {
                this.fail_request(&sid, &id);
            }
        });
        true
    }

    /// Asks for a page, frame or worker. `None` if it is gone before there is an answer.
    async fn ask_for(self: &Arc<Self>, sid: &str, q: Question, key: String) -> Option<Outcome> {
        let got = tokio::select! {
            got = self.ask(q, key.clone(), None, None) => Some(got),
            () = self.gone(sid) => None,
        };
        // Or an answer that comes now would be for the next one who asks the same.
        if got.is_none() {
            self.approvals.withdraw(&self.id, &key);
        }
        got
    }

    /// Tells whoever waits that something about the session is different.
    pub(crate) fn told(&self) {
        self.changed.notify_waiters();
    }

    pub(crate) fn changed(&self) -> tokio::sync::futures::Notified<'_> {
        self.changed.notified()
    }

    /// Returns once a page, frame or worker is gone, and with it whatever it was waiting for.
    async fn gone(&self, sid: &str) {
        loop {
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            {
                let st = self.state.lock();
                let tab = st.sids.get(sid).and_then(|t| st.tabs.get(t));
                if tab.is_none_or(|t| t.crashed) && !st.workers.contains_key(sid) {
                    return;
                }
            }
            changed.await;
        }
    }

    /// One thing less that waits for the user. What it stopped starts only now, be it a
    /// request or what a dialog held up.
    fn answered(&self, tab: u32, held: &(u32, String), request: Option<RequestKey>) {
        let mut guard = self.state.lock();
        let st = &mut *guard;
        if let Some(i) = st.consent.held.iter().position(|h| h == held) {
            st.consent.held.remove(i);
        }
        st.consent.answers += 1;
        let request = request.filter(|k| st.net.is_open(k));
        if let Some(t) = st.tabs.get_mut(&tab) {
            let now = Instant::now();
            t.watch.since = now;
            t.watch.open.values_mut().for_each(|p| p.since = now);
            if let Some(key) = request {
                t.watch.released(key);
            }
        }
    }

    /// Leaves a dialog open until the user has decided about it.
    fn ask_about_dialog(
        self: &Arc<Self>,
        st: &mut State,
        sid: &Arc<str>,
        tab: u32,
        kind: Kind,
        message: String,
        text: Option<String>,
    ) {
        let held = (tab, format!("dialog {message}"));
        st.consent.held.push(held.clone());
        st.consent.asking.push(tab);
        let page = st.tabs.get(&tab).map(|t| t.url.clone()).unwrap_or_default();
        let (this, sid) = (self.clone(), sid.clone());
        tokio::spawn(async move {
            let q = Question {
                kind: Some(kind),
                action: "Answer OK to a dialog".into(),
                page: PageSays {
                    label: message.clone(),
                    ..Default::default()
                },
                ..this.question(&page)
            };
            // Others can bring up the same words, about something else.
            let key = format!("dialog in t{tab} on {page}: {message}");
            let Some(got) = this.ask_for(&sid, q, key).await else {
                this.state.lock().consent.asking.retain(|t| *t != tab);
                return this.answered(tab, &held, None);
            };
            let mut reply = json!({ "accept": got == Outcome::Allowed });
            if let Some(t) = text {
                reply["promptText"] = t.into();
            }
            {
                let mut st = this.state.lock();
                st.consent.asking.retain(|t| *t != tab);
                match refusal(got, kind) {
                    // A call in another tab has not waited for it.
                    Some(e) if !st.its(tab) => {
                        let text = format!("blocked: {}", e.message);
                        push_notice(&mut st, tab, text, None);
                    }
                    None if !st.its(tab) => {}
                    Some(e) => st.consent.refused = Some(e),
                    // Agent steps wait for the dialog, so this is still its step.
                    None => st.consent.give(kind, tab),
                }
            }
            this.cdp
                .send(Some(&sid), "Page.handleJavaScriptDialog", reply);
            this.answered(tab, &held, None);
        });
    }

    fn fail_request(&self, sid: &str, id: &Value) {
        self.cdp.send(
            Some(sid),
            "Fetch.failRequest",
            json!({ "requestId": id, "errorReason": "BlockedByClient" }),
        );
    }

    fn why_read_only(&self) -> &'static str {
        match self.limit.get() {
            Some(airlock_vault::Guard::ReadOnly) => "this session is read-only",
            _ => "this account is read-only",
        }
    }

    pub(crate) fn read_only(&self, kind: Kind) -> Error {
        let what = kind.describe();
        Error::new(
            Code::ReadOnlyAccount,
            format!("{}, which rules out {what}", self.why_read_only()),
        )
        .hint("only the user can change that in the Airlock app")
    }

    /// A question about this session, still without its point.
    pub(crate) fn question(&self, url: &str) -> Question {
        let host = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string));
        let (goal, agent, task) = {
            let st = self.state.lock();
            (st.goal.clone(), st.agent.clone(), st.task.clone())
        };
        Question {
            session: self.id.clone(),
            account: self.account.get().map(|b| b.account().alias.clone()),
            goal,
            agent,
            task,
            host: host.unwrap_or_default(),
            url: self.url(url, 500),
            ..Default::default()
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
        self.forget_target(sid);
        self.changed.notify_waiters();
    }

    fn forget_target(&self, sid: &str) {
        let mut st = self.state.lock();
        st.blank.remove(sid);
        st.workers.remove(sid);
        if st.shared.remove(sid).is_some() {
            for t in st.tabs.values_mut() {
                t.watch.open.retain(|(s, _), _| &**s != sid);
            }
        }
        let Some(tab) = st.sids.remove(sid) else {
            return;
        };
        let is_page = st.tabs.get(&tab).is_some_and(|t| &*t.sid == sid);
        if is_page {
            let gone = st.tabs.remove(&tab);
            st.sids.retain(|_, t| *t != tab);
            // Nobody answers for it any more.
            st.consent.held.retain(|(t, _)| *t != tab);
            st.consent.asking.retain(|t| *t != tab);
            st.consent.turns.remove(&tab);
            // What happened in it is told to whoever works in the one that opened it.
            let opener = gone.and_then(|t| t.opener);
            if let Some(o) = opener.filter(|o| st.tabs.contains_key(o)) {
                for n in st.notices.iter_mut().filter(|n| n.tab == tab) {
                    n.tab = o;
                }
                for (_, t) in st.downloads.values_mut().filter(|(_, t)| *t == tab) {
                    *t = o;
                }
            }
            prune_docs(&mut st);
            if st.active == tab {
                st.active = match st.named {
                    // Never on to one that the call did not name.
                    Some(t) if st.tabs.contains_key(&t) => t,
                    Some(_) => 0,
                    None if st.home.is_some() => st.home(),
                    None => st.tabs.keys().next_back().copied().unwrap_or(0),
                };
            }
            if !st.closed {
                let home = st.home();
                let now = if st.tabs.is_empty() {
                    "; no tabs remain".into()
                } else if home == 0 {
                    String::new()
                } else {
                    format!("; active tab is now t{home}")
                };
                push_notice(&mut st, 0, format!("tab t{tab} closed{now}"), None);
            }
        } else if let Some(t) = st.tabs.get_mut(&tab) {
            t.watch.open.retain(|(s, _), _| &**s != sid);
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
        self.handle_event(sid, method, p);
        self.changed.notify_waiters();
    }

    fn handle_event(self: &Arc<Self>, sid: &Arc<str>, method: &str, p: &Value) {
        // Needs an answer whatever state the tab is in: the page waits for it.
        if method == "Fetch.requestPaused" {
            if !self.intercept(sid, p) {
                self.cdp.send(
                    Some(sid),
                    "Fetch.continueRequest",
                    json!({ "requestId": p["requestId"] }),
                );
            }
            return;
        }

        let mut guard = self.state.lock();
        let st = &mut *guard;
        let Some(&tab_id) = st.sids.get(sid) else {
            st.shared_worker(sid, method, p);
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
                remove_subtree(&mut tab.frames, gone);
                prune_docs(st);
            }
            "Page.frameNavigated" => {
                let f = &p["frame"];
                let id = str_of(f, "id").to_string();
                let parent = f["parentId"].as_str().map(str::to_string);
                if let Some(b) = self.account.get() {
                    let url = str_of(f, "url");
                    if !st.blank.contains(sid) {
                        b.visited(url);
                    }
                    // Requests are checked before they are sent, so this should be
                    // unreachable. It is here because the sites are a promise.
                    let outside = url.starts_with("http")
                        && url::Url::parse(url)
                            .is_ok_and(|u| !b.account().covers(u.host_str().unwrap_or_default()));
                    if outside && parent.is_none() && !self.interactive && !st.blank.contains(sid) {
                        tracing::error!("closing a tab that left the account's sites");
                        self.cdp.send(
                            None,
                            "Target.closeTarget",
                            json!({ "targetId": tab.target_id }),
                        );
                    }
                }
                if parent.is_none() && *sid == tab.sid {
                    tab.main_frame = id.clone();
                    tab.navigations += 1;
                    tab.url = format!("{}{}", str_of(f, "url"), str_of(f, "urlFragment"));
                    tab.dom_ready = false;
                    tab.expecting = false;
                    tab.hung = false;
                    tab.watch = Watch::new(5);
                    tab.endless.clear();
                    tab.frames.clear();
                }
                if parent.is_some() || *sid != tab.sid {
                    tab.watch.landed(sid, &id, str_of(f, "loaderId"));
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
                // Refs into the document that was here are dead now.
                st.docs
                    .retain(|_, f| *f != p["frame"]["id"].as_str().unwrap_or_default());
                prune_docs(st);
            }
            "Page.navigatedWithinDocument" if p["frameId"] == tab.main_frame.as_str() => {
                tab.url = str_of(p, "url").to_string();
                if std::mem::take(&mut tab.expecting) {
                    tab.dom_ready = true;
                }
            }
            "Page.frameRequestedNavigation"
                if p["frameId"] == tab.main_frame.as_str() && p["disposition"] == "currentTab" =>
            {
                tab.going = Some(Instant::now());
            }
            "Page.frameStartedLoading" if p["frameId"] == tab.main_frame.as_str() => {
                tab.going = None;
                tab.dom_ready = false;
                tab.expecting = false;
            }
            "Page.frameStoppedLoading" if p["frameId"] == tab.main_frame.as_str() => {
                tab.dom_ready = true;
            }
            // Of a frame that shares its process with the one around it, nothing else is told.
            "Page.frameStoppedLoading" => tab.watch.parsed(sid, Some(str_of(p, "frameId"))),
            "Page.domContentEventFired" if *sid == tab.sid => {
                tab.dom_ready = true;
                tab.watch.since = Instant::now();
            }
            "Page.domContentEventFired" => tab.watch.parsed(sid, None),
            "Page.javascriptDialogOpening" if !self.interactive && st.control.user => {
                st.control.dialog = Some(OpenDialog {
                    kind: str_of(p, "type").to_string(),
                    message: str_of(p, "message").to_string(),
                    default: str_of(p, "defaultPrompt").to_string(),
                    sid: sid.clone(),
                });
            }
            "Page.javascriptDialogClosed" => st.control.dialog = None,
            "Page.screencastFrame" => {
                self.cdp.send(
                    Some(sid),
                    "Page.screencastFrameAck",
                    json!({ "sessionId": p["sessionId"] }),
                );
                st.control.frame(p);
            }
            "Page.javascriptDialogOpening" if !self.interactive => {
                let kind = str_of(p, "type").to_string();
                let own = st.its(tab_id);
                let answer = match kind.as_str() {
                    "alert" | "beforeunload" => DialogAnswer::Accept(None),
                    // The step's answer is for what the step brought up.
                    _ if own => std::mem::take(&mut st.dialog),
                    _ => DialogAnswer::Dismiss,
                };
                let sensitive = (self.guard().is_some() && kind != "alert")
                    .then(|| guard::dialog(str_of(p, "message")))
                    .flatten();
                let sensitive = sensitive.filter(|k| !st.consent.granted(*k));
                let answer = match (answer, sensitive) {
                    (DialogAnswer::Accept(text), Some(k)) if kind != "beforeunload" => {
                        let message = self.clip(str_of(p, "message"), 500);
                        if self.guard() == Some(airlock_vault::Guard::ReadOnly) {
                            st.consent.refused = Some(self.read_only(k));
                            DialogAnswer::Dismiss
                        } else if !st.consent.asking.contains(&tab_id) {
                            return self.ask_about_dialog(st, sid, tab_id, k, message, text);
                        } else {
                            DialogAnswer::Dismiss
                        }
                    }
                    (a, _) => a,
                };
                let (accept, text) = match answer {
                    DialogAnswer::Accept(t) => (true, t),
                    DialogAnswer::Dismiss => (false, None),
                };
                let mut msg = format!(
                    "{kind} dialog {}",
                    if accept { "accepted" } else { "dismissed" }
                );
                if !accept && own && st.consent.refused.is_none() {
                    msg.push_str(" (repeat the step with dialog=\"accept\" to accept it)");
                }
                let said = Said::Dialog(kind, str_of(p, "message").into());
                push_notice(st, tab_id, msg, Some(said));
                let mut reply = json!({ "accept": accept });
                if let Some(t) = text {
                    reply["promptText"] = t.into();
                }
                self.cdp
                    .send(Some(sid), "Page.handleJavaScriptDialog", reply);
            }
            "Page.fileChooserOpened" => {
                let node = p["backendNodeId"].clone();
                if st.control.user {
                    st.control.chooser = Some((sid.clone(), node));
                } else if let Some((_, files)) = st.chooser.take_if(|(t, _)| *t == tab_id) {
                    self.cdp.send(
                        Some(sid),
                        "DOM.setFileInputFiles",
                        json!({ "files": files, "backendNodeId": node }),
                    );
                } else {
                    push_notice(
                        st,
                        tab_id,
                        "the page asked for a file; repeat the step as action=upload with files"
                            .into(),
                        None,
                    );
                }
            }
            "Inspector.targetCrashed" => {
                tab.crashed = true;
                push_notice(st, tab_id, format!("tab t{tab_id} crashed"), None);
            }
            "Network.requestWillBeSent" => {
                // What a worker imports is not called a script.
                let kind = match str_of(p, "type") {
                    "Other" if !tab.frames.values().any(|f| f.sid == *sid) => "Script",
                    k => k,
                };
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                if matches!(kind, "Document" | "XHR" | "Fetch" | "Script" | "Stylesheet") {
                    let req = &p["request"];
                    let (method, url) = (str_of(req, "method"), str_of(req, "url"));
                    let loading = !tab.dom_ready;
                    let program = kind == "Script" || url.ends_with(".wasm");
                    tab.watch
                        .started(key.clone(), loading, program, method, url);
                    let waited = tab.watch.open.contains_key(&key);
                    let main = kind == "Document" && p["frameId"] == tab.main_frame.as_str();
                    let kind = if main { "main" } else { kind };
                    timing::sent(tab_id, &key.1, kind, waited, req);
                    tab.posts += u32::from(kind == "Document" || method != "GET");
                    if kind == "Document" && p["frameId"] == tab.main_frame.as_str() {
                        tab.posted = method == "POST";
                    }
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
                            since: Instant::now(),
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
                tab.watch.answered(&key);
                // The document of a frame may have to wait for a process of its own.
                if p["type"] != "Document" || p["frameId"] == tab.main_frame.as_str() {
                    tab.watch.fed(&key);
                }
                timing::answered(&key.1, r);
                st.net.responded(&key, status, str_of(r, "mimeType"));
            }
            "Network.dataReceived" => {
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                tab.watch.fed(&key);
            }
            "Network.loadingFinished" => {
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                tab.watch.ended(&key);
                timing::over(&key.1);
                if let Some(req) = st.net.finished(&key) {
                    let size = p["encodedDataLength"].as_f64().unwrap_or(0.0) as u64;
                    if size > MAX_BODY {
                        st.net.push(req, size, None);
                    } else {
                        st.bodies_pending += 1;
                        self.capture_body(key, req, size);
                    }
                }
            }
            "Network.loadingFailed" => {
                let key = (sid.clone(), str_of(p, "requestId").to_string());
                tab.watch.ended(&key);
                timing::over(&key.1);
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
            let _pending = PendingBody(this.clone());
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
                let body = body.filter(|b| b.len() as u64 <= MAX_BODY).map(|b| {
                    let shape = serde_json::from_str::<Value>(&b)
                        .map_or_else(|_| "not valid JSON".into(), |v| shape(&v));
                    (b, shape)
                });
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

    /// Whether a step that asked for a download is running.
    pub(crate) fn wants_download(&self) -> bool {
        self.state.lock().download_quota > 0
    }

    /// Lets the browser save files into this session's folder, or stops it.
    pub(crate) async fn allow_downloads(&self, allow: bool) {
        self.state.lock().download_quota = if allow { MAX_DOWNLOADS } else { 0 };
        let _ = self
            .cdp
            .call(
                None,
                "Browser.setDownloadBehavior",
                json!({
                    "behavior": if allow { "allowAndName" } else { "deny" },
                    "browserContextId": self.context_id,
                    "downloadPath": self.downloads,
                    "eventsEnabled": true,
                }),
            )
            .await;
    }

    pub(crate) fn download_started(&self, guid: &str, name: &str, frame: &str) {
        let name = safe_filename(&self.scrub(name.into()));
        let mut st = self.state.lock();
        let mut tabs = st.tabs.iter();
        let tab = tabs.find(|(_, t)| t.frames.contains_key(frame));
        let tab = tab.map_or(0, |(id, _)| *id);
        let said = Some(Said::File(name.clone()));
        if st.download_quota == 0 {
            push_notice(
                &mut st,
                tab,
                "a download was blocked; if you want the file, repeat the step with download=true"
                    .into(),
                said,
            );
            return;
        }
        st.download_quota -= 1;
        push_notice(&mut st, tab, "download started".into(), said);
        st.downloads.insert(guid.to_string(), (name, tab));
    }

    pub(crate) fn downloading(&self) -> bool {
        !self.state.lock().downloads.is_empty()
    }

    /// Returns true when the download belonged to this session.
    pub(crate) fn download_progress(&self, guid: &str, state: &str, received: u64) -> bool {
        let mut st = self.state.lock();
        if state == "inProgress" {
            let ours = st.downloads.get(guid).map(|(_, tab)| *tab);
            if let Some(tab) = ours.filter(|_| received > MAX_DOWNLOAD_BYTES) {
                st.downloads.remove(guid);
                push_notice(
                    &mut st,
                    tab,
                    "a download was cancelled: too large".into(),
                    None,
                );
                self.cdp.send(
                    None,
                    "Browser.cancelDownload",
                    json!({ "guid": guid, "browserContextId": self.context_id }),
                );
            }
            return ours.is_some();
        }
        let Some((name, tab)) = st.downloads.remove(guid) else {
            return false;
        };
        if state != "completed" {
            push_notice(&mut st, tab, "the download failed".into(), None);
            return true;
        }
        let to = unique_path(&self.downloads, &name);
        let msg = match std::fs::rename(self.downloads.join(guid), &to) {
            Ok(()) => format!("download finished: {}", to.display()),
            Err(e) => format!("download finished but could not be saved: {e}"),
        };
        push_notice(&mut st, tab, msg, None);
        true
    }

    /// Tabs as `t1* host, t2 host`, when there is more than one.
    pub(crate) fn tab_line(&self) -> String {
        let st = self.state.lock();
        if st.tabs.len() < 2 {
            return String::new();
        }
        let home = st.home();
        let tabs: Vec<_> = st
            .tabs
            .iter()
            .map(|(id, t)| {
                let host = url::Url::parse(&t.url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .unwrap_or_else(|| "blank".into());
                format!("t{id}{} {host}", if *id == home { "*" } else { "" })
            })
            .collect();
        format!("tabs: {}\n", tabs.join(", "))
    }

    // ---- queries ----

    /// Does what a crash of Chrome's network process does.
    #[doc(hidden)]
    pub async fn clear_cookies_for_test(&self) {
        let p = json!({ "browserContextId": self.context_id });
        self.cdp
            .call(None, "Storage.clearCookies", p)
            .await
            .unwrap();
    }

    /// Whether every tab has been closed.
    pub fn is_empty(&self) -> bool {
        self.state.lock().tabs.is_empty()
    }

    pub(crate) fn active_tab(&self) -> Result<u32> {
        let active = self.state.lock().active;
        self.usable_tab(active)
    }

    /// Fails unless there is a page in it to work with.
    pub(crate) fn usable_tab(&self, id: u32) -> Result<u32> {
        let mut st = self.state.lock();
        st.last_used = Instant::now();
        if st.closed {
            return Err(Error::new(Code::SessionNotFound, "session is closed"));
        }
        if self.cdp.is_closed() {
            return Err(Error::new(Code::BrowserGone, "the browser exited")
                .hint("open a new session; the browser restarts automatically"));
        }
        match st.tabs.get(&id) {
            None if !st.tabs.is_empty() => Err(no_tab(&st, id)),
            None => Err(Error::new(Code::TabNotFound, "the session has no open tab")
                .hint("use the navigate action to open one")),
            Some(t) if t.crashed => Err(Error::new(Code::PageCrashed, "the page crashed")
                .hint("navigate to recover; the tab will be replaced")),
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
        if self.state.lock().tabs.len() >= self.max_tabs {
            return Err(Error::new(Code::TabLimit, "too many open tabs")
                .hint("close one with close_tab first"));
        }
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
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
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
            let _ = tokio::time::timeout(Duration::from_millis(50), changed).await;
        }
    }

    // ---- page access ----

    /// Makes sure our library runs in `frame`, returning its (tag, context).
    async fn ensure_world(&self, tab: u32, frame: &str) -> Result<(Arc<str>, i64), CdpError> {
        let (sid, doc) = {
            let st = self.state.lock();
            let f = st
                .tabs
                .get(&tab)
                .and_then(|t| t.frames.get(frame))
                .ok_or_else(|| lost("No frame"))?;
            (f.sid.clone(), f.doc.clone())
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
        let tag = self.state.lock().tags.next();
        let got: Arc<str> = self
            .eval_in(&sid, ctx, &format!("({INJECT})({tag:?})"))
            .await?
            .as_str()
            .unwrap_or(&tag)
            .into();
        let mut st = self.state.lock();
        let f = st
            .tabs
            .get_mut(&tab)
            .and_then(|t| t.frames.get_mut(frame))
            .filter(|f| f.sid == sid)
            .ok_or_else(|| lost("No frame"))?;
        f.doc = Some((got.clone(), ctx));
        st.docs.insert(got.clone(), frame.to_string());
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
                message: self.clip(msg, 300),
            });
        }
        Ok(r["result"]["value"].take())
    }

    /// What inject.js offers, told how much has to go along with what it cuts.
    pub(crate) fn library(&self) -> String {
        match self.account.get() {
            Some(b) => format!("__airlock.keep({})", b.spare()),
            None => "__airlock".into(),
        }
    }

    /// Evaluates `__airlock.<call>` in a frame.
    pub(crate) async fn page_call(&self, tab: u32, frame: &str, call: &str) -> Result<Value> {
        let mut v = self.page_call_raw(tab, frame, call).await?;
        self.finish_cuts(&mut v).await;
        Ok(v)
    }

    /// The same for callers that `scrub` all of the answer. Until then nothing may be done to
    /// its texts.
    pub(crate) async fn page_call_raw(&self, tab: u32, frame: &str, call: &str) -> Result<Value> {
        self.page_eval(tab, frame, &format!("{}.{call}", self.library()))
            .await
    }

    /// Evaluates an expression in our world of a frame, surviving navigations
    /// underneath.
    pub(crate) async fn page_eval(&self, tab: u32, frame: &str, expr: &str) -> Result<Value> {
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
                self.eval_in(&sid, ctx, expr).await
            };
            let res = async {
                tokio::select! {
                    r = res => Ok(r),
                    () = self.dialog_asks(tab) => Err(dialog_is_up()),
                }
            };
            // Our own calls take milliseconds. Silence means the page is stuck in a
            // loop; once that is known, don't wait as long again.
            let hung = self.with_tab(tab, |t| t.hung)?;
            let limit = Duration::from_secs(if hung { 1 } else { 8 });
            let Ok(res) = tokio::time::timeout(limit, res).await else {
                return Err(self.unresponsive(tab));
            };
            let res = res?;
            if hung {
                let _ = self.with_tab(tab, |t| t.hung = false);
            }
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

    /// Records that the page's main thread is stuck.
    /// Returns once a dialog of the page waits for the user. Until it is answered the
    /// page does nothing at all.
    pub(crate) async fn dialog_asks(&self, tab: u32) {
        let asks = || {
            let st = self.state.lock();
            st.consent.asking.iter().any(|t| st.related(*t, tab))
        };
        while !asks() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    pub(crate) fn unresponsive(&self, tab: u32) -> Error {
        let _ = self.with_tab(tab, |t| t.hung = true);
        Error::new(Code::PageUnresponsive, "the page stopped responding")
            .hint("navigate to recover; the tab will be replaced")
    }

    /// Calls a function on the element hosting `frame`, in its parent document.
    /// `None` when `frame` is the top of the page.
    pub(crate) async fn on_frame_owner(
        &self,
        tab: u32,
        frame: &str,
        function: &str,
        args: &[f64],
    ) -> Result<Option<(String, Value)>> {
        let up = self.with_tab(tab, |t| {
            let parent = t.frames.get(frame)?.parent.clone()?;
            let sid = t.frames.get(&parent)?.sid.clone();
            Some((parent, sid))
        })?;
        let Some((parent, sid)) = up else {
            return Ok(None);
        };
        let work = async {
            let (_, ctx) = self.ensure_world(tab, &parent).await?;
            let call = |m: &str, p: Value| self.cdp.call(Some(&sid), m, p);
            let owner = call("DOM.getFrameOwner", json!({ "frameId": frame })).await?;
            let node = call(
                "DOM.resolveNode",
                json!({ "backendNodeId": owner["backendNodeId"], "executionContextId": ctx }),
            )
            .await?;
            let object = &node["object"]["objectId"];
            let args: Vec<_> = args.iter().map(|a| json!({ "value": a })).collect();
            let r = call(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object,
                    "functionDeclaration": function,
                    "arguments": args,
                    "returnByValue": true,
                }),
            )
            .await;
            self.cdp.send(
                Some(&sid),
                "Runtime.releaseObject",
                json!({ "objectId": object }),
            );
            Ok::<_, CdpError>(r?["result"]["value"].take())
        };
        match tokio::time::timeout(Duration::from_secs(5), work).await {
            Ok(v) => Ok(Some((parent, v?))),
            Err(_) => Err(self.unresponsive(tab)),
        }
    }

    /// Parses `kqx12` and finds the live frame whose document issued it.
    pub(crate) async fn resolve_ref(&self, tab: u32, r: &str) -> Result<FrameRef> {
        let r = r.trim().trim_start_matches('[').trim_end_matches(']');
        let digits = r.find(|c: char| c.is_ascii_digit()).unwrap_or(0);
        let (doc, n) = r.split_at(digits);
        let Some(n) = n
            .parse::<u32>()
            .ok()
            .filter(|_| (3..=4).contains(&doc.len()))
        else {
            return Err(
                Error::bad(format!("{:?} is not an element ref", clip(r, 40)))
                    .hint("refs look like kqx12 and come from observe or act output"),
            );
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
            let frame = st.docs.get(doc).cloned().ok_or_else(stale)?;
            let t = st
                .tabs
                .get(&tab)
                .ok_or_else(|| Error::new(Code::TabNotFound, "tab is gone"))?;
            if !t.frames.contains_key(&frame) {
                let has = |t: &Tab| {
                    let f = t.frames.get(&frame).and_then(|f| f.doc.as_ref());
                    f.is_some_and(|(tag, _)| **tag == *doc)
                };
                let Some((other, _)) = st.tabs.iter().find(|(_, t)| has(t)) else {
                    return Err(stale());
                };
                return Err(Error::new(
                    Code::WrongTab,
                    format!("{r} is in tab t{other}, and this works in t{tab}"),
                )
                .hint(format!("give tab \"t{other}\" beside session")));
            }
            frame
        };
        let (current, _) = self.ensure_world(tab, &frame).await?;
        if *current != *doc {
            return Err(stale());
        }
        let sid = self
            .with_tab(tab, |t| t.frames.get(&frame).map(|f| f.sid.clone()))?
            .ok_or_else(stale)?;
        Ok(FrameRef { frame, sid, n })
    }

    /// Puts files into a file input, as if chosen by hand.
    pub(crate) async fn set_files(&self, tab: u32, r: &FrameRef, files: &[PathBuf]) -> Result<()> {
        let (_, ctx) = self.ensure_world(tab, &r.frame).await?;
        let call = |m: &str, p: Value| self.cdp.call(Some(&r.sid), m, p);
        let el = call(
            "Runtime.evaluate",
            json!({ "expression": format!("__airlock.elementOf({})", r.n), "contextId": ctx }),
        )
        .await?;
        let object = &el["result"]["objectId"];
        let set = call(
            "DOM.setFileInputFiles",
            json!({ "files": files, "objectId": object }),
        )
        .await;
        self.cdp.send(
            Some(&r.sid),
            "Runtime.releaseObject",
            json!({ "objectId": object }),
        );
        set?;
        Ok(())
    }

    /// Id of the history entry `by` steps away, unless that is a blank page.
    pub(crate) async fn history_entry(&self, sid: &str, by: i64) -> Result<Option<Value>> {
        let h = self
            .cdp
            .call(Some(sid), "Page.getNavigationHistory", json!({}))
            .await?;
        let i = h["currentIndex"].as_i64().unwrap_or(0) + by;
        let entry = usize::try_from(i).ok().and_then(|i| h["entries"].get(i));
        Ok(entry
            .filter(|e| e["url"] != "about:blank")
            .map(|e| e["id"].clone()))
    }

    async fn frame_owner(&self, parent_sid: &str, frame: &str) -> Result<Value> {
        let mut r = self
            .cdp
            .call(
                Some(parent_sid),
                "DOM.getFrameOwner",
                json!({ "frameId": frame }),
            )
            .await?;
        Ok(r["backendNodeId"].take())
    }

    /// Scrolls every frame between the top of the page and `frame` into view.
    pub(crate) async fn reveal_frame(&self, tab: u32, frame: &str) -> Result<()> {
        let chain = self.with_tab(tab, |t| {
            let mut chain = Vec::new();
            let mut cur = frame.to_string();
            while let Some(p) = t.frames.get(&cur).and_then(|f| f.parent.clone()) {
                let Some(sid) = t.frames.get(&p).map(|f| f.sid.clone()) else {
                    break;
                };
                chain.push((sid, std::mem::replace(&mut cur, p)));
                if chain.len() > 16 {
                    break;
                }
            }
            chain
        })?;
        for (sid, f) in chain.into_iter().rev() {
            let owner = self.frame_owner(&sid, &f).await?;
            let _ = self
                .cdp
                .call(
                    Some(&sid),
                    "DOM.scrollIntoViewIfNeeded",
                    json!({ "backendNodeId": owner }),
                )
                .await;
        }
        Ok(())
    }

    /// Reads every visible frame of a tab. Credentials are taken out here, before
    /// anything is searched or cut to size: an agent that chooses the search or the
    /// cut could otherwise piece one together.
    pub(crate) async fn read_page(&self, tab: u32) -> Result<PageView> {
        let _t = timed("snapshot");
        timing::on_tab(tab);
        let mut frames = self.read_frames(tab).await?;
        if self.account.get().is_some() {
            self.refresh_secrets().await;
            let clean = |s: &mut String| *s = self.scrub(std::mem::take(s));
            for v in &mut frames {
                v.lines.iter_mut().for_each(clean);
                v.focused.iter_mut().for_each(clean);
                clean(&mut v.title);
                clean(&mut v.url);
            }
        }
        Ok(PageView::new(frames))
    }

    /// Reads the page again and again to learn when its text changes. For measuring only.
    pub(crate) async fn probe(&self) {
        if !timing::probing() {
            return std::future::pending().await;
        }
        loop {
            let start = Instant::now();
            if let Ok(tab) = self.active_tab()
                && let Ok(v) = self.read_frames(tab).await
            {
                timing::text(tab, &PageView::new(v).lines, start.elapsed());
            }
            tokio::time::sleep(start.elapsed().max(Duration::from_millis(25))).await;
        }
    }

    /// The page first. As it comes, with secrets.
    async fn read_frames(&self, tab: u32) -> Result<Vec<FrameSnap>> {
        let snap = |v: Value| {
            serde_json::from_value::<FrameSnap>(v)
                .map_err(|e| Error::new(Code::Internal, format!("snapshot: {e}")))
        };
        let mut all = self.in_shown_frames(tab, "snap()").await?.into_iter();
        let mut frames = vec![snap(all.next().unwrap_or_default())?];
        frames.extend(all.filter_map(|v| snap(v).ok()));
        Ok(frames)
    }

    /// Asks the page and every frame of it that people see, in the order they are read.
    /// The first answer is that of the page. Their texts are only for `scrub`, as they may be cut.
    pub(crate) async fn in_shown_frames(&self, tab: u32, call: &str) -> Result<Vec<Value>> {
        let (main, children) = self.with_tab(tab, |t| {
            let main = t.main_frame.clone();
            let mut kids: Vec<_> = t
                .frames
                .iter()
                .filter(|(id, _)| **id != main)
                .filter_map(|(id, f)| Some((f.order, id.clone(), f.parent.clone()?)))
                .collect();
            kids.sort();
            kids.truncate(30);
            (main, kids)
        })?;

        // Hidden and pixel-sized frames are trackers or bait, not content.
        const VISIBLE: &str = "function () { const r = this.getBoundingClientRect(); \
            return r.width >= 20 && r.height >= 20 && __airlock.seen(this); }";
        let kids = join_all(children.into_iter().map(|(_, id, parent)| async move {
            let seen = self.on_frame_owner(tab, &id, VISIBLE, &[]).await;
            if !matches!(seen, Ok(Some((_, Value::Bool(true))))) {
                return (id, parent, None);
            }
            let ask = self.page_call_raw(tab, &id, call);
            let v = tokio::time::timeout(Duration::from_secs(3), ask).await;
            (id, parent, v.ok().and_then(Result::ok))
        }));
        let (first, kids) = tokio::join!(self.page_call_raw(tab, &main, call), kids);
        let mut out = vec![first?];
        // A frame inside a hidden frame is hidden too. Parents sort before children.
        let mut shown = HashSet::from([main]);
        for (id, parent, k) in kids {
            let Some(k) = k.filter(|_| shown.contains(&parent)) else {
                continue;
            };
            shown.insert(id);
            out.push(k);
        }
        Ok(out)
    }

    /// Waits until the page has reacted: navigation finished, requests answered, nothing
    /// left to do. Returns as soon as that holds.
    pub(crate) async fn settle(&self, tab: u32, frame: Option<&str>, cap: Duration) -> Settled {
        const TICK: Duration = Duration::from_millis(12);
        /// Tickers and animations never go quiet; don't insist.
        const RESTLESS: Duration = Duration::from_millis(1000);
        const PATIENCE: Duration = Duration::from_millis(4000);
        let start = Instant::now();
        let mut quiet_since: Option<Instant> = None;
        let mut reasons = Reasons::new();
        self.input_done(tab, frame).await;
        let mut why = Why::Quiet;
        loop {
            reasons.spent(why);
            why = Why::Quiet;
            if start.elapsed() > cap {
                return Settled { timed_out: true };
            }
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            let (frames, workers, before) = match self.at_work(tab, frame) {
                Work::Gone => return Settled { timed_out: false },
                Work::Busy(w) => {
                    why = w;
                    quiet_since = None;
                    // Patience runs out without an event.
                    let _ = tokio::time::timeout(TICK, changed).await;
                    continue;
                }
                Work::Quiet {
                    frames,
                    workers,
                    before,
                } => (frames, workers, before),
            };
            // A worker answers when it is not computing. What it found has then been sent.
            let free = join_all(workers.iter().map(|w| self.worker_free(tab, w)));
            tokio::select! {
                _ = tokio::time::timeout(cap.saturating_sub(start.elapsed()), free) => {}
                () = self.dialog_asks(tab) => continue,
            }
            let since = *quiet_since.get_or_insert_with(Instant::now);
            let restless = RESTLESS.saturating_sub(since.elapsed());
            if restless.is_zero() {
                return Settled { timed_out: false };
            }
            let ask = |frame: String, top: bool, limit: Duration| async move {
                let call = format!("rest({top}, {})", limit.as_millis());
                self.ask_once(tab, &frame, &call).await
            };
            let mut frames = frames.into_iter();
            let first = frames.next().unwrap_or_default();
            // Other sites' frames run by themselves. They get as much time as it takes to
            // see that they are still.
            const OTHERS: Duration = Duration::from_millis(150);
            let others =
                join_all(frames.map(|f| tokio::time::timeout(OTHERS * 2, ask(f, false, OTHERS))));
            let left = cap.saturating_sub(start.elapsed());
            let all = async { tokio::join!(ask(first, true, restless), others) };
            let first = tokio::select! {
                r = tokio::time::timeout(left.min(PATIENCE), all) => match r {
                    Ok((first, _)) => first,
                    // Out of time, which says nothing about the page.
                    Err(_) if left < PATIENCE => return Settled { timed_out: true },
                    Err(_) => {
                        // A page that is only slow to rest still answers.
                        const ANSWER: Duration = Duration::from_millis(500);
                        let main = self.with_tab(tab, |t| t.main_frame.clone());
                        let main = main.unwrap_or_default();
                        let asked = self.ask_once(tab, &main, "quietFor()");
                        if tokio::time::timeout(ANSWER, asked).await.is_err() {
                            self.unresponsive(tab);
                        }
                        return Settled { timed_out: true };
                    }
                },
                () = self.dialog_asks(tab) => continue,
            };
            let rests = match first {
                Ok(v) => v == true,
                // The document went away.
                Err(_) => {
                    let _ = tokio::time::timeout(TICK, changed).await;
                    continue;
                }
            };
            // Requests the page started before answering may still be queued on our side.
            // One that never rests can have started some as well.
            self.cdp.caught_up().await;
            match self.at_work(tab, frame) {
                Work::Quiet { before: now, .. }
                    if now == before || !rests && now.navigations == before.navigations =>
                {
                    return Settled { timed_out: false };
                }
                _ => continue,
            }
        }
    }

    /// What a tab is doing, as far as the browser told us.
    fn at_work(&self, tab: u32, frame: Option<&str>) -> Work {
        let mut guard = self.state.lock();
        let st = &mut *guard;
        // The user decides now how it goes on, and that can take a while.
        let waiting = st.waits(tab);
        let of = |(s, on): (&Arc<str>, &u32)| (*on == tab).then(|| s.clone());
        let mut workers: Vec<_> = st.sids.iter().filter_map(of).collect();
        let shared = st.shared.iter();
        let shared = shared.filter(|(s, (t, own))| *t == tab || *own && st.shows(tab, s));
        workers.extend(shared.map(|(s, _)| s.clone()));
        let tabs = &mut st.tabs;
        let Some(t) = tabs.get_mut(&tab).filter(|t| !t.crashed && !waiting) else {
            return Work::Gone;
        };
        let patience = if t.dom_ready {
            Duration::from_secs(3)
        } else {
            Duration::from_secs(15)
        };
        let going = |t: Instant| t.elapsed() < Duration::from_secs(1);
        if !t.ready || !t.dom_ready || t.going.is_some_and(going) {
            return Work::Busy(Why::Loading);
        }
        if t.watch.busy(patience) {
            return Work::Busy(Why::Requests);
        }
        let first = match frame {
            Some(f) if t.frames.contains_key(f) => f,
            _ => &t.main_frame,
        };
        let mut frames = vec![first.to_string()];
        let mut asked = HashSet::from([t.frames.get(first).map(|f| f.sid.clone())]);
        let mut all: Vec<_> = t.frames.iter().collect();
        all.sort_by_key(|(_, f)| f.order);
        for (id, f) in all {
            // One of each process will do.
            if frames.len() < 9 && asked.insert(Some(f.sid.clone())) {
                frames.push(id.clone());
            }
        }
        let before = Before {
            navigations: t.navigations,
            last_end: t.watch.last_end.map(|(at, _)| at),
        };
        let worker = |s: &Arc<str>| !t.frames.values().any(|f| f.sid == *s);
        workers.retain(worker);
        Work::Quiet {
            frames,
            workers: workers
                .into_iter()
                .filter(|w| !t.endless.contains(w))
                .collect(),
            before,
        }
    }

    /// Waits until a worker has nothing to compute. One that never stops is asked once.
    async fn worker_free(&self, tab: u32, sid: &Arc<str>) {
        const PATIENCE: Duration = Duration::from_millis(2500);
        let ask = self
            .cdp
            .call(Some(sid), "Runtime.evaluate", json!({ "expression": "0" }));
        // One that the page has stopped never answers.
        let gone = async {
            loop {
                let mut changed = std::pin::pin!(self.changed.notified());
                changed.as_mut().enable();
                {
                    let st = self.state.lock();
                    if !st.sids.contains_key(sid) && !st.shared.contains_key(sid) {
                        return;
                    }
                }
                changed.await;
            }
        };
        let done = async {
            tokio::select! {
                _ = ask => {}
                () = gone => {}
            }
        };
        if tokio::time::timeout(PATIENCE, done).await.is_err() {
            let _ = self.with_tab(tab, |t| t.endless.insert(sid.clone()));
        }
    }

    /// Evaluates `__airlock.<call>` in a frame, unless its document goes away.
    async fn ask_once(&self, tab: u32, frame: &str, call: &str) -> Result<Value, CdpError> {
        let done = async {
            let (_, ctx) = self.ensure_world(tab, frame).await?;
            let sid = self
                .with_tab(tab, |t| t.frames.get(frame).map(|f| f.sid.clone()))
                .ok()
                .flatten()
                .ok_or_else(|| lost("No frame"))?;
            self.eval_in(&sid, ctx, &format!("__airlock.{call}")).await
        };
        let r = done.await;
        if r.as_ref().is_err_and(CdpError::is_context_lost) {
            let _ = self.with_tab(tab, |t| {
                if let Some(f) = t.frames.get_mut(frame) {
                    f.doc = None;
                }
            });
        }
        r
    }

    /// Waits until the page has handled the input and everything it started then has
    /// been reported. On a busy computer that takes longer than any fixed window.
    async fn input_done(&self, tab: u32, frame: Option<&str>) {
        if self.state.lock().waits(tab) {
            return;
        }
        let Ok(Some((frame, navigations))) = self.with_tab(tab, |t| {
            let frame = match frame {
                Some(f) if t.frames.contains_key(f) => f.to_string(),
                _ => t.main_frame.clone(),
            };
            t.watch.held.then_some((frame, t.navigations))
        }) else {
            return;
        };
        // A page that is on its way out never answers; its successor counts anyway.
        let left = async {
            loop {
                let mut changed = std::pin::pin!(self.changed.notified());
                changed.as_mut().enable();
                let on = self.with_tab(tab, |t| t.dom_ready && t.navigations == navigations);
                if !on.unwrap_or(false) {
                    return;
                }
                changed.await;
            }
        };
        tokio::select! {
            _ = self.ask_once(tab, &frame, "quietFor()") => {}
            () = left => {}
            () = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
        self.cdp.caught_up().await;
        let _ = self.with_tab(tab, |t| {
            t.watch.held = false;
            t.watch.since = Instant::now();
        });
    }

    /// From here on, requests count as caused by the current step.
    pub(crate) fn watch(&self, tab: u32, fresh: bool) {
        let _ = self.with_tab(tab, |t| {
            if fresh && t.dom_ready {
                let mut open = std::mem::take(&mut t.watch.open);
                open.retain(|_, p| p.asked);
                t.watch = Watch {
                    open,
                    ..Watch::new(3)
                };
            } else {
                t.watch.held = true;
                t.watch.polled.clear();
                t.watch.polled_paths.clear();
            }
        });
    }

    /// Closes a crashed or stuck tab and returns a new one in its place.
    pub(crate) async fn replace_tab(&self, tab: u32) -> Result<u32> {
        let (target, by_name) = self.with_tab(tab, |t| (t.target_id.clone(), t.by_name))?;
        self.state.lock().active = 0;
        self.close_target(tab, &target).await?;
        let new = self.new_tab().await?;
        let st = &mut *self.state.lock();
        for t in [&mut st.named, &mut st.home] {
            *t = t.map(|t| if t == tab { new } else { t });
        }
        if st.at == tab {
            st.at = new;
        }
        for n in st.notices.iter_mut().filter(|n| n.tab == tab) {
            n.tab = new;
        }
        if let Some(t) = st.tabs.get_mut(&new) {
            t.by_name = by_name;
        }
        Ok(new)
    }

    pub(crate) async fn close_target(&self, tab: u32, target: &str) -> Result<()> {
        self.cdp
            .call(None, "Target.closeTarget", json!({ "targetId": target }))
            .await?;
        for _ in 0..100 {
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            if !self.state.lock().tabs.contains_key(&tab) {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_millis(10), changed).await;
        }
        Ok(())
    }

    /// Records that a navigation was requested, so that `settle` waits for it even
    /// if the browser has not reported it yet.
    pub(crate) fn expect_navigation(&self, tab: u32) -> Result<()> {
        self.with_tab(tab, |t| {
            t.expecting = true;
            t.dom_ready = false;
            t.status = None;
        })
    }

    /// The requested navigation will not happen after all.
    pub(crate) fn navigation_over(&self, tab: u32) {
        let _ = self.with_tab(tab, |t| {
            if std::mem::take(&mut t.expecting) {
                t.dom_ready = true;
            }
        });
    }

    /// A shorter wait for steps that rarely cause more than a local update:
    /// returns at once unless a request or navigation started.
    pub(crate) async fn settle_briefly(&self, tab: u32, frame: Option<&str>, cap: Duration) {
        self.input_done(tab, frame).await;
        let busy = self
            .with_tab(tab, |t| !t.dom_ready || !t.watch.open.is_empty())
            .unwrap_or(false);
        if busy {
            self.settle(tab, frame, cap).await;
        }
    }

    /// Waits for JSON bodies that are still on their way from the browser.
    pub(crate) async fn bodies_ready(&self) {
        for _ in 0..100 {
            if self.state.lock().bodies_pending == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Hosts the egress guard refused, phrased for the agent.
    pub(crate) fn blocked_reason(&self, url: &str) -> Option<(String, Denial)> {
        let host = url::Url::parse(url).ok()?.host_str()?.to_string();
        self.egress.denial_for(&host).map(|d| (host, d))
    }
}

/// The readable part of a request body, for the user to judge. `hide` takes secrets out.
fn body_fields(body: &str, hide: impl Fn(String) -> String) -> Vec<(String, String)> {
    let clip = |t: &str, max| clip(&hide(t.into()), max);
    let show = |v: &Value| {
        clip(
            &v.as_str().map_or_else(|| v.to_string(), str::to_string),
            500,
        )
    };
    if let Ok(mut v) = serde_json::from_str::<Value>(body) {
        redact::json(&mut v);
        return match &v {
            Value::Object(m) => m
                .iter()
                .take(40)
                .map(|(k, v)| (clip(k, 80), show(v)))
                .collect(),
            v => vec![("body".into(), clip(&v.to_string(), 2000))],
        };
    }
    if body.starts_with("--") || body.contains('=') && !body.contains('\n') {
        return guard::fields(body)
            .into_iter()
            .take(40)
            .map(|(k, v)| {
                let secret = redact::is_secret_name(&k) || redact::looks_like_token(&v);
                let v = if secret {
                    redact::HIDDEN.into()
                } else {
                    clip(&v, 500)
                };
                (clip(&k, 80), v)
            })
            .collect();
    }
    vec![("body".into(), clip(body, 1000))]
}

fn origin(url: &str) -> Option<String> {
    let origin = url::Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

pub(crate) fn push_notice(st: &mut State, tab: u32, text: String, page: Option<Said>) {
    if st.notices.len() >= 30 {
        st.notices.pop_front();
    }
    st.notices.push_back(Notice { tab, text, page });
}

pub(crate) fn dialog_is_up() -> Error {
    Error::new(
        Code::AwaitingUser,
        "a dialog of the page is waiting for the user's answer",
    )
    .hint("the page goes on when the user has answered; use wait, or look again later")
}

/// Why something is not done, for the agent. `None` if it may be.
pub(crate) fn refusal(got: Outcome, kind: Kind) -> Option<Error> {
    let what = kind.describe();
    Some(match got {
        Outcome::Allowed => return None,
        Outcome::Denied => Error::new(Code::Declined, format!("the user declined {what}"))
            .hint("do not try to reach the same result another way; ask the user how to go on"),
        Outcome::Unanswered => Error::new(
            Code::AwaitingUser,
            format!("the user has not answered yet; nothing was done ({what})"),
        )
        .hint("the question is still open in Airlock: repeat exactly this step to keep waiting"),
        Outcome::NobodyThere => Error::new(
            Code::ApprovalUnavailable,
            format!("{what} needs the user's approval, and the Airlock app is not running"),
        )
        .hint("ask the user to open the Airlock app, then repeat the step"),
    })
}

fn lost(msg: &str) -> CdpError {
    CdpError::Protocol {
        method: "frame lookup".into(),
        code: 0,
        message: msg.into(),
    }
}

/// Forgets the documents of frames that are gone.
fn prune_docs(st: &mut State) {
    let tabs = &st.tabs;
    st.docs
        .retain(|_, f| tabs.values().any(|t| t.frames.contains_key(f)));
}

/// Hands out document tags, each one once: a ref must never fit two documents. The
/// order is random. Consonants only, so that no tag reads as a word.
struct Tags {
    used: u32,
    step: u32,
    start: u32,
}

impl Tags {
    const LETTERS: &[u8] = b"bcdfghjkmnpqrstvwxz";
    const SHORT: u32 = 19 * 19 * 19;

    fn new() -> Self {
        Self {
            used: 0,
            // Any step that is not a multiple of 19 visits every tag.
            step: rand::random_range(0..100) * 19 + rand::random_range(1..19),
            start: rand::random_range(0..Self::SHORT),
        }
    }

    fn next(&mut self) -> String {
        let n = self.used;
        self.used += 1;
        // Four letters once those of three are used up.
        let (len, n, all) = match n.checked_sub(Self::SHORT) {
            None => (3, n, Self::SHORT),
            Some(n) => (4, n % (Self::SHORT * 19), Self::SHORT * 19),
        };
        let mut v = (u64::from(n) * u64::from(self.step) + u64::from(self.start)) % u64::from(all);
        (0..len)
            .map(|_| {
                let c = Self::LETTERS[(v % 19) as usize];
                v /= 19;
                c as char
            })
            .collect()
    }
}

fn remove_subtree(frames: &mut HashMap<String, Frame>, root: &str) {
    frames.remove(root);
    let kids: Vec<String> = frames
        .iter()
        .filter(|(_, f)| f.parent.as_deref() == Some(root))
        .map(|(id, _)| id.clone())
        .collect();
    for k in kids {
        remove_subtree(frames, &k);
    }
}

struct PendingBody(Weak<Session>);

impl Drop for PendingBody {
    fn drop(&mut self) {
        if let Some(s) = self.0.upgrade() {
            s.state.lock().bodies_pending -= 1;
        }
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
    fn document_tags_never_repeat() {
        let mut tags = Tags::new();
        let mut seen = HashSet::new();
        for i in 0..50_000 {
            let t = tags.next();
            assert_eq!(t.len(), if i < 6859 { 3 } else { 4 });
            assert!(seen.insert(t));
        }
    }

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
}
