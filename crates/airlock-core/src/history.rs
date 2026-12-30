//! What agents did and saw, for the user to look at later.
//!
//! Every session has a book in the vault's journal, which shows when it was tampered
//! with. It is written by a thread of its own, so that no step waits for the disk.
//! What the user does themselves is not in it, only that they took over.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use airlock_vault::journal::{Health, Journal, Reading, Trouble};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::account::blocking;
use crate::action::{DialogChoice, ObserveMode, ObserveOptions, Step, tab_id};
use crate::approvals::{Outcome, PageSays, Picture, Question};
use crate::engine::Engine;
use crate::error::{Code, Error, Result};
use crate::guard::Kind;
use crate::redact::{self, HIDDEN};
use crate::session::{HELD, Session};
use crate::snapshot::clip;
use crate::tools::ToolOutput;

/// Milliseconds since 1970.
pub(crate) fn now_ms() -> u64 {
    let at = SystemTime::now().duration_since(UNIX_EPOCH);
    at.map_or(0, |d| d.as_millis() as u64)
}

/// Longer texts are cut. An agent sees at most a little less by default.
const MAX_TEXT: usize = 20_000;
/// What may wait for a slow disk, in bytes. Beyond that the record ends.
const MAX_WAITING: usize = 64 << 20;
/// What stays in memory of one text that the agent saw, and how many entries do.
const MAX_BRIEF: usize = 300;
const MAX_RECENT: usize = 20_000;
/// Elements whose names are remembered. Their refs are never used twice.
const MAX_ELEMENTS: usize = 50_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    /// The agent is about to do these things.
    Act {
        steps: Vec<String>,
    },
    /// The agent looks at the page.
    Look {
        what: String,
    },
    /// What it was told.
    Saw {
        text: String,
        failed: bool,
        /// A screenshot, base64.
        #[serde(skip_serializing_if = "Option::is_none")]
        image: Option<String>,
    },
    /// The user is asked. `id` tells which answer belongs to it.
    Asked {
        id: String,
        kind: Option<Kind>,
        action: String,
        host: String,
        inside: Option<String>,
        message: Option<String>,
        page: Box<PageSays>,
        files: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        picture: Option<Picture>,
    },
    Answered {
        id: String,
        kind: Option<Kind>,
        outcome: Outcome,
        /// Also for everything else of this kind here.
        lasting: bool,
    },
    /// Something that changes data went through, and why that was all right.
    Passed {
        kind: Option<Kind>,
        what: String,
        why: String,
    },
    Blocked {
        what: String,
        why: String,
    },
    TookOver,
    GaveBack,
    /// The user told the agent to wait, and to go on.
    Paused,
    WentOn,
    /// What the user wrote to an agent in the app.
    Told {
        text: String,
    },
    /// What that agent answered.
    Said {
        text: String,
    },
    /// The stored login was used.
    SignedIn {
        error: Option<String>,
    },
    Closed {
        why: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Milliseconds since 1970.
    pub at: u64,
    #[serde(flatten)]
    pub event: Event,
}

impl Entry {
    /// Without pictures and long texts.
    fn brief(&self) -> Self {
        let event = match &self.event {
            Event::Saw { text, failed, .. } => Event::Saw {
                text: clip(text, MAX_BRIEF),
                failed: *failed,
                image: None,
            },
            e => {
                let mut e = e.clone();
                if let Event::Asked { picture, .. } = &mut e {
                    *picture = None;
                }
                e
            }
        };
        Self { at: self.at, event }
    }
}

/// What a session was opened for.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct About {
    pub session: String,
    pub account: Option<String>,
    /// On a copy of the account that cannot change anything.
    pub copy: bool,
    pub goal: String,
    /// Where it was to go first.
    pub url: Option<String>,
    /// The agent's name for itself.
    pub agent: Option<String>,
    /// The task it was for, if that was given in the app.
    pub task: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PastSession {
    /// Name of its record. Session ids may repeat.
    pub name: String,
    /// Seconds since 1970.
    pub at: u64,
    pub open: bool,
    #[serde(flatten)]
    pub about: About,
}

#[derive(Debug, Default, Serialize)]
pub struct History {
    /// Latest first.
    pub sessions: Vec<PastSession>,
    /// What is wrong with this list, if anything.
    pub trouble: Option<Trouble>,
    /// When the user last deleted sessions from it, and how many.
    pub cleared: Option<(u64, usize)>,
}

#[derive(Debug, Serialize)]
pub struct Record {
    /// `None` where something was changed and cannot be read any more.
    pub entries: Vec<Option<Entry>>,
    pub health: Health,
}

/// The book of a running session, and what is in it in short for whoever watches.
pub(crate) struct Log {
    recent: watch::Sender<Vec<Entry>>,
    tx: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    waiting: Arc<AtomicUsize>,
    /// Elements as the agent was shown them, by ref.
    elements: Mutex<HashMap<String, String>>,
}

impl Log {
    /// `keep` is for how long older books stay, if that is to be checked now.
    pub fn start(
        journal: impl FnOnce() -> airlock_vault::Result<Arc<Journal>> + Send + 'static,
        about: &About,
        keep: Option<Duration>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let about = serde_json::to_string(about).expect("serialisable");
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        let writer = std::thread::spawn(move || {
            let write = || {
                let journal = journal()?;
                let mut book = journal.start(&about)?;
                if let Some(k) = keep {
                    let _ = journal.delete(Some(k));
                }
                for e in &rx {
                    // Empty: there was more than could be kept.
                    if e.is_empty() {
                        book.abandon();
                        return Err(std::io::Error::other("the disk is too slow").into());
                    }
                    book.add(&e)?;
                    left.fetch_sub(e.len(), Ordering::Relaxed);
                }
                Ok::<_, airlock_vault::Error>(())
            };
            if let Err(e) = write() {
                tracing::warn!("the history of a session is not complete: {e}");
            }
        });
        Self {
            tx: Mutex::new(Some(tx)),
            writer: Mutex::new(Some(writer)),
            waiting,
            ..Self::fleeting()
        }
    }

    /// One that is gone with its session.
    pub fn fleeting() -> Self {
        Self {
            recent: watch::Sender::default(),
            tx: Mutex::default(),
            writer: Mutex::default(),
            waiting: Arc::default(),
            elements: Mutex::default(),
        }
    }

    fn add(&self, event: Event) {
        let at = now_ms();
        let mut slot = self.tx.lock();
        let entry = Entry { at, event };
        self.recent.send_if_modified(|all| {
            let room = all.len() < MAX_RECENT;
            if room {
                all.push(entry.brief());
            }
            room
        });
        if let Some(tx) = &*slot {
            let mut raw = serde_json::to_vec(&entry).expect("serialisable");
            let full = self.waiting.fetch_add(raw.len(), Ordering::Relaxed) > MAX_WAITING;
            if full {
                raw.clear();
            }
            if tx.send(raw).is_err() || full {
                *slot = None;
            }
        }
    }

    /// Remembers the elements in what the agent is shown, such as `[kqx12 button "Save"]`.
    fn show(&self, text: &str) {
        let mut all = self.elements.lock();
        for line in text.lines() {
            for (at, _) in line.match_indices('[') {
                let token = &line[at..];
                let Some((r, rest)) = token[1..].split_once(' ') else {
                    continue;
                };
                let letters = r.trim_end_matches(|c: char| c.is_ascii_digit());
                let is_ref = letters.len() < r.len()
                    && !letters.is_empty()
                    && letters.bytes().all(|b| b.is_ascii_lowercase());
                if is_ref && r.len() < 16 {
                    if all.len() >= MAX_ELEMENTS {
                        all.clear();
                    }
                    // Names are in quotes and may have a bracket in them.
                    let quoted = rest.find("\"]").map(|e| e + 1);
                    let end = quoted.or_else(|| rest.find(']')).unwrap_or(rest.len());
                    let name = format!("[{r} {}]", clip(&rest[..end], 160));
                    all.insert(r.to_string(), name);
                }
            }
        }
    }

    /// A step in words. `hide` takes secrets out, which has to happen before anything is cut.
    fn describe(&self, s: &Step, hide: impl Fn(String) -> String) -> String {
        let clip = |t: &str, max| clip(&hide(t.into()), max);
        let mut out = s.action.replace('_', " ");
        let known = s
            .target
            .as_deref()
            .map(|r| (r, self.elements.lock().get(r).cloned()));
        // What was typed is only told where it is known not to be a secret.
        let secret = match &known {
            Some((_, Some(name))) => wants_secret(name),
            Some((_, None)) => true,
            None => false,
        };
        let el = known.map(|(r, name)| name.unwrap_or_else(|| format!("[{r}]")));
        let mut add = |t: String| {
            out.push(' ');
            out.push_str(&t);
        };
        if let Some(u) = &s.url {
            add(clip(&redact::whole_url(u), 500));
        }
        if let Some(t) = &s.text {
            add(match secret || redact::looks_like_token(t.trim()) {
                true => HIDDEN.into(),
                false => format!("{:?}", clip(t, 2000)),
            });
        }
        if let Some(n) = &s.name {
            add(match redact::looks_like_token(n.trim()) {
                true => HIDDEN.into(),
                false => format!("{:?}", clip(n, 500)),
            });
        }
        if let Some(v) = &s.values {
            add(clip(&format!("{v:?}"), 500));
        }
        for t in [&s.key, &s.direction, &s.tab].into_iter().flatten() {
            add(t.clone());
        }
        if let Some(el) = el {
            add(match s.action.as_str() {
                "type" | "select" | "upload" => format!("into {el}"),
                _ => el,
            });
        }
        if let Some(n) = s.nth {
            add(format!("(number {n} of that name)"));
        }
        if !s.files.is_empty() {
            add(format!("{:?}", s.files));
        }
        if s.checked == Some(false) {
            add("off".into());
        }
        if let Some(ms) = s.ms {
            add(format!("{ms} ms"));
        }
        let more = [
            (s.submit, "and press Enter"),
            (s.append, "after what is there"),
            (s.double, "twice"),
            (s.download, "and save files"),
            (s.new_tab, "in a new tab"),
            (s.gone, "until it is gone"),
            (
                s.dialog == Some(DialogChoice::Accept),
                "and accept a dialog",
            ),
        ];
        for (_, t) in more.iter().filter(|m| m.0) {
            add(t.to_string());
        }
        out
    }

    /// Closes the book. Waits until everything is written.
    async fn finish(&self) {
        self.tx.lock().take();
        let writer = self.writer.lock().take();
        if let Some(w) = writer {
            let done = tokio::task::spawn_blocking(move || w.join());
            // The account must not stay in use because the disk hangs.
            let _ = tokio::time::timeout(Duration::from_secs(10), done).await;
        }
    }
}

/// Whether an element is one that takes a secret, by its role and name.
fn wants_secret(name: &str) -> bool {
    // Without its ref.
    let name = name.split_once(' ').map_or(name, |(_, n)| n);
    let words = || name.split(|c: char| !c.is_alphanumeric());
    redact::is_secret_name(name)
        || words().any(redact::is_secret_name)
        || ["card", "code", "passphrase"]
            .iter()
            .any(|w| name.to_lowercase().contains(w))
}

/// Hides secrets in everything but pictures and our own words.
fn scrub_all(v: &mut Value, scrub: &impl Fn(String) -> String) {
    match v {
        Value::String(s) => *s = scrub(std::mem::take(s)),
        Value::Array(a) => a.iter_mut().for_each(|v| scrub_all(v, scrub)),
        Value::Object(o) => o
            .iter_mut()
            .filter(|(k, _)| {
                !matches!(
                    k.as_str(),
                    "picture" | "image" | "type" | "kind" | "outcome" | "id"
                )
            })
            .for_each(|(_, v)| scrub_all(v, scrub)),
        _ => {}
    }
}

impl Session {
    pub(crate) fn log(&self, event: Event) {
        let Some(log) = self.log.get() else { return };
        let mut v = serde_json::to_value(event).expect("serialisable");
        scrub_all(&mut v, &|s| self.scrub_all(s));
        match serde_json::from_value(v) {
            Ok(event) => log.add(event),
            Err(e) => tracing::error!("something is missing from the history: {e}"),
        }
    }

    /// What has happened here so far, from one entry on, without pictures and long texts.
    pub fn entries(&self, from: usize) -> Vec<Entry> {
        let all = self.log.get().map(|l| l.recent.borrow());
        all.and_then(|a| a.get(from..).map(<[_]>::to_vec))
            .unwrap_or_default()
    }

    pub(crate) fn has_ended(&self) -> bool {
        let last = |l: &Log| matches!(l.recent.borrow().last(), Some(e) if matches!(e.event, Event::Closed { .. }));
        self.log.get().is_some_and(last)
    }

    /// Changes whenever there are more of them.
    pub fn entries_grow(&self) -> watch::Receiver<Vec<Entry>> {
        match self.log.get() {
            Some(l) => l.recent.subscribe(),
            None => watch::channel(Vec::new()).1,
        }
    }

    /// Notes what the user writes to the agent, and returns it as the agent may read it:
    /// without what is stored for signing in, should they have pasted that.
    pub fn user_wrote(&self, text: &str) -> String {
        let text = self.scrub_all(text.into());
        // From here on the agent knows these words, so a page may show them too.
        self.heard(&text);
        self.log(Event::Told { text: text.clone() });
        text
    }

    /// Notes what the agent writes to the user.
    pub fn agent_wrote(&self, text: &str) {
        self.log(Event::Said { text: text.into() });
    }

    pub(crate) fn log_steps(&self, tab: Option<&str>, steps: &[Step]) {
        if let Some(log) = self.log.get() {
            let place = in_tab(tab);
            let steps = steps
                .iter()
                .map(|s| log.describe(s, |t| self.scrub_all(t)) + &place);
            let steps = steps.collect();
            self.log(Event::Act { steps });
        }
    }

    pub(crate) fn log_look(&self, o: &ObserveOptions) {
        let Some(log) = self.log.get() else { return };
        let mut what = match o.mode {
            ObserveMode::Page => "page",
            ObserveMode::Diff => "changes",
            ObserveMode::Network => "network",
            ObserveMode::Screenshot => "screenshot",
        }
        .to_string();
        if let Some(r) = &o.target {
            let name = log.elements.lock().get(r).cloned();
            what += &format!(" {}", name.unwrap_or_else(|| format!("[{r}]")));
        }
        if let Some(n) = o.id {
            what += &format!(" #{n}");
        }
        what += &in_tab(o.tab.as_deref());
        for (k, v) in [("find", &o.find), ("path", &o.path)] {
            if let Some(v) = v {
                what += &format!(" {k} {v:?}");
            }
        }
        self.log(Event::Look { what });
    }

    /// Notes what the agent is told. Secrets are hidden in it already, but for those that the
    /// agent has said itself.
    pub(crate) fn log_output(&self, out: &ToolOutput) {
        let Some(log) = self.log.get() else { return };
        let text = self.scrub_all(out.as_text());
        log.show(&text);
        let image = out.content.iter().find_map(|c| c["data"].as_str());
        log.add(Event::Saw {
            text: clip(&text, MAX_TEXT),
            failed: out.is_error,
            image: image.map(str::to_string),
        });
    }

    /// Ends the session's record.
    pub(crate) async fn end_log(&self, why: &str) {
        if let Some(log) = self.log.get() {
            log.add(Event::Closed { why: why.into() });
            log.finish().await;
        }
    }

    /// Asks the user and keeps a record of it.
    pub(crate) async fn ask(
        &self,
        q: Question,
        key: String,
        picture: Option<Picture>,
        patience: Option<Duration>,
    ) -> Outcome {
        let a = &self.approvals;
        // Whoever calls may have more time than that.
        let patience = patience.unwrap_or_else(|| HELD.max(*self.patience.lock()));
        if self.log.get().is_none() {
            return a.ask(q, key, picture, patience).await;
        }
        let (kind, host, what) = (
            q.kind,
            q.host.clone(),
            format!("{}: {}", q.action, q.page.label),
        );
        let stands = || kind.is_some_and(|k| a.stands(&self.id, k, &host));
        if stands() {
            self.log(Event::Passed {
                kind,
                what,
                why: "allowed until the session ends".into(),
            });
            return Outcome::Allowed;
        }
        // One question may be asked again and again until it is answered.
        let id = format!("{:x}", Sha256::digest(&key))[..12].to_string();
        if a.anybody_there() && !a.known(&self.id, &key) {
            self.log(Event::Asked {
                id: id.clone(),
                kind,
                action: q.action.clone(),
                host: q.host.clone(),
                inside: q.inside.clone(),
                message: q.message.clone(),
                page: Box::new(q.page.clone()),
                files: q.files.iter().map(|f| f.path.clone()).collect(),
                picture: picture.clone(),
            });
        }
        let outcome = a.ask(q, key, picture, patience).await;
        self.log(match outcome {
            Outcome::NobodyThere => Event::Blocked {
                what,
                why: "the app was not there to ask".into(),
            },
            _ => Event::Answered {
                id,
                kind,
                outcome,
                lasting: outcome == Outcome::Allowed && stands(),
            },
        });
        outcome
    }
}

impl From<Reading> for Record {
    fn from(r: Reading) -> Self {
        let entries = r.records.iter().map(|r| {
            let r = r.as_ref()?;
            // Something a later version wrote is still something.
            Some(serde_json::from_slice(r).unwrap_or_else(|_| Entry {
                at: 0,
                event: Event::Look {
                    what: "(written by another version of Airlock)".into(),
                },
            }))
        });
        Self {
            entries: entries.collect(),
            health: r.health,
        }
    }
}

impl Record {
    /// Takes the pictures out, which are most of it. What is left of one is empty.
    pub fn without_pictures(mut self) -> Self {
        for e in self.entries.iter_mut().flatten() {
            if let Some(p) = e.event.picture_mut() {
                p.clear();
            }
        }
        self
    }

    /// The picture of one entry, base64.
    pub fn picture(mut self, entry: usize) -> Option<String> {
        let e = self.entries.get_mut(entry)?.as_mut()?;
        e.event.picture_mut().map(std::mem::take)
    }
}

impl Event {
    fn picture_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Saw { image, .. } => image.as_mut(),
            Self::Asked { picture, .. } => picture.as_mut().map(|p| &mut p.data),
            _ => None,
        }
    }
}

impl Engine {
    /// Starts the record of a session, unless there is to be none.
    pub(crate) async fn start_log(self: &Arc<Self>, s: &Session, about: About) {
        let cfg = self.config();
        if cfg.interactive {
            return;
        }
        let vault = match cfg.history_days {
            0 => None,
            _ => match self.vault().await {
                Ok(v) => Some(v),
                // Then there is no account in this session either.
                Err(e) if e.code == Code::VaultLocked => None,
                Err(e) => {
                    tracing::warn!("no history: {}", e.message);
                    None
                }
            },
        };
        let Some(vault) = vault else {
            let _ = s.log.set(Log::fleeting());
            return;
        };
        let keep = {
            let day = Duration::from_secs(24 * 60 * 60);
            let mut last = self.tidied.lock();
            let due = last.is_none_or(|t: Instant| t.elapsed() > day);
            due.then(|| {
                *last = Some(Instant::now());
                day * cfg.history_days
            })
        };
        // Conversations go with the records of what was done in them.
        if let Some(k) = keep {
            let vault = vault.clone();
            tokio::task::spawn_blocking(move || {
                if let Err(e) = vault.remove_talks(Some(k)) {
                    tracing::warn!("old conversations could not be deleted: {e}");
                }
            });
        }
        let _ = s.log.set(Log::start(move || vault.journal(), &about, keep));
    }

    pub(crate) async fn journal(self: &Arc<Self>) -> Result<Option<Arc<Journal>>> {
        let dir = self.config().vault.dir.clone();
        if !blocking(move || Ok(airlock_vault::Vault::exists(&dir))).await? {
            return Ok(None);
        }
        let v = self.vault().await?;
        blocking(move || v.existing_journal()).await
    }

    /// Past and running sessions of agents.
    pub async fn history(self: &Arc<Self>) -> Result<History> {
        let Some(j) = self.journal().await? else {
            return Ok(History::default());
        };
        let shelf = blocking(move || j.books()).await?;
        let sessions = shelf.books.into_iter().map(|b| PastSession {
            name: b.name,
            at: b.at,
            open: b.open,
            about: serde_json::from_str(&b.about).unwrap_or_default(),
        });
        Ok(History {
            sessions: sessions.collect(),
            trouble: shelf.trouble,
            cleared: shelf.cleared,
        })
    }

    /// One session's record, and whether it is as it was written.
    pub async fn past_session(self: &Arc<Self>, name: &str) -> Result<Record> {
        let missing = || Error::bad("there is no such session in the history");
        let j = self.journal().await?.ok_or_else(missing)?;
        let name = name.to_string();
        let r = blocking(move || match j.read(&name) {
            Err(airlock_vault::Error::NotFound(_)) => Ok(None),
            r => r.map(Some),
        });
        Ok(r.await?.ok_or_else(missing)?.into())
    }

    /// Checks all records. Returns those that are not as they were written.
    pub async fn check_history(self: &Arc<Self>) -> Result<Vec<(String, Health)>> {
        let Some(j) = self.journal().await? else {
            return Ok(Vec::new());
        };
        blocking(move || {
            let mut bad = Vec::new();
            for b in j.books()?.books {
                let health = j.read_book(&b)?.health;
                if matches!(health, Health::Whole | Health::Open) {
                    continue;
                }
                // Or it was closed or deleted meanwhile.
                match j.read(&b.name) {
                    Ok(r) if matches!(r.health, Health::Whole | Health::Open) => {}
                    Ok(r) => bad.push((b.name, r.health)),
                    Err(airlock_vault::Error::NotFound(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(bad)
        })
        .await
    }

    /// Deletes the records of all sessions that are closed, and all conversations. One that
    /// goes on is written again.
    pub async fn clear_history(self: &Arc<Self>) -> Result<()> {
        let Some(j) = self.journal().await? else {
            return Ok(());
        };
        let vault = self.vault().await?;
        blocking(move || {
            vault.remove_talks(None)?;
            j.delete(None)
        })
        .await
    }
}

/// Where it was done, if that was said.
fn in_tab(tab: Option<&str>) -> String {
    let id = tab.and_then(|t| tab_id(t).ok());
    id.map_or(String::new(), |id| format!(" (in tab t{id})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log() -> Log {
        Log::start(
            || Err(airlock_vault::Error::Locked),
            &About::default(),
            None,
        )
    }

    #[test]
    fn steps_are_told_without_what_is_secret() {
        let log = log();
        log.show(
            "[ab1 textbox \"To\"] [ab2 textbox \"API Key\"]\n[ab3 textbox \"Card number\"] [ab4 button \"Go [now]\"] [ab5 password \"Kennwort\"]",
        );
        // However long ago it was shown.
        for i in 0..50 {
            log.show(&format!("[cd{i} link \"x\"]"));
        }
        let step = |action: &str, r: &str, text: Option<&str>| {
            let s = Step {
                action: action.into(),
                target: Some(r.into()),
                text: text.map(Into::into),
                ..Default::default()
            };
            log.describe(&s, |t| t)
        };
        assert_eq!(
            step("type", "ab1", Some("ada")),
            "type \"ada\" into [ab1 textbox \"To\"]"
        );
        assert_eq!(
            step("click", "ab4", None),
            "click [ab4 button \"Go [now]\"]"
        );
        let token = "sk_live_51Hx8Kq2eZvKYlo2C9fW3";
        let named = |name: &str| {
            let s = Step {
                action: "click".into(),
                name: Some(name.into()),
                nth: Some(2),
                ..Default::default()
            };
            log.describe(&s, |t| t)
        };
        assert_eq!(named("Save"), "click \"Save\" (number 2 of that name)");
        assert!(!named(token).contains(token));
        for (r, t) in [
            ("ab2", "short"),
            ("ab3", "4111222233334444"),
            ("ab5", "hunter2"),
            ("zz9", "unknown"),
            ("ab1", token),
        ] {
            let told = step("type", r, Some(t));
            assert!(told.contains(HIDDEN) && !told.contains(t), "{told}");
        }
    }

    #[test]
    fn a_password_that_is_one_of_our_words_hides_nothing_of_ours() {
        let e = Event::Answered {
            id: "allowed".into(),
            kind: Some(Kind::Delete),
            outcome: Outcome::Allowed,
            lasting: true,
        };
        let mut v = serde_json::to_value(e).unwrap();
        scrub_all(&mut v, &|s| {
            s.replace("allowed", HIDDEN).replace("delete", HIDDEN)
        });
        assert!(matches!(
            serde_json::from_value(v),
            Ok(Event::Answered { lasting: true, .. })
        ));
    }
}
