//! What agents did and saw, for the user to look at later.
//!
//! Every session has a book in the vault's journal, which shows when it was tampered
//! with. It is written by a thread of its own, so that no step waits for the disk.
//! What the user does themselves is not in it, only that they took over.

use std::collections::VecDeque;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use airlock_vault::journal::{Health, Journal, Trouble};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::account::blocking;
use crate::action::{DialogChoice, ObserveMode, ObserveOptions, Step};
use crate::approvals::{Outcome, PageSays, Picture, Question};
use crate::engine::Engine;
use crate::error::{Code, Error, Result};
use crate::guard::Kind;
use crate::redact::{self, HIDDEN};
use crate::session::{HELD, Session};
use crate::snapshot::clip;
use crate::tools::ToolOutput;

/// Longer texts are cut. An agent sees at most a little less by default.
const MAX_TEXT: usize = 20_000;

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

/// The book of a running session.
pub(crate) struct Log {
    tx: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    /// What the agent was shown last, to tell what a ref stands for.
    shown: Mutex<VecDeque<String>>,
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
        let writer = std::thread::spawn(move || {
            let write = || {
                let journal = journal()?;
                let mut book = journal.start(&about)?;
                if let Some(k) = keep {
                    let _ = journal.delete(Some(k));
                }
                for e in &rx {
                    book.add(&e)?;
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
            shown: Mutex::default(),
        }
    }

    fn add(&self, event: Event) {
        let at = SystemTime::now().duration_since(UNIX_EPOCH);
        let at = at.map_or(0, |d| d.as_millis() as u64);
        if let Some(tx) = &*self.tx.lock() {
            let raw = serde_json::to_vec(&Entry { at, event }).expect("serialisable");
            let _ = tx.send(raw);
        }
    }

    fn show(&self, text: &str) {
        let mut shown = self.shown.lock();
        shown.push_front(text.to_string());
        shown.truncate(8);
    }

    /// The element as the agent saw it, such as `[kqx12 button "Save"]`.
    fn element(&self, r: &str) -> String {
        let start = format!("[{r} ");
        for t in self.shown.lock().iter() {
            if let Some(at) = t.find(&start) {
                let line = t[at..].lines().next().unwrap_or_default();
                let end = line.find(']').map_or(line.len(), |e| e + 1);
                return clip(&line[..end], 120);
            }
        }
        format!("[{r}]")
    }

    /// A step in words.
    fn describe(&self, s: &Step) -> String {
        let mut out = s.action.replace('_', " ");
        let el = s.target.as_deref().map(|r| self.element(r));
        let mut add = |t: String| {
            out.push(' ');
            out.push_str(&t);
        };
        if let Some(u) = &s.url {
            add(redact::url(u));
        }
        if let Some(t) = &s.text {
            let into = el.as_deref().unwrap_or_default().to_lowercase();
            let secret = [
                "passw", "passcode", "code", "card", "cvc", "cvv", "secret", "pin",
            ];
            add(match secret.iter().any(|w| into.contains(w)) {
                true => HIDDEN.into(),
                false => format!("{:?}", clip(t, 2000)),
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
            let _ = tokio::task::spawn_blocking(move || w.join()).await;
        }
    }
}

/// Hides secrets in everything but pictures.
fn scrub_all(v: &mut Value, scrub: &impl Fn(String) -> String) {
    match v {
        Value::String(s) => *s = scrub(std::mem::take(s)),
        Value::Array(a) => a.iter_mut().for_each(|v| scrub_all(v, scrub)),
        Value::Object(o) => o
            .iter_mut()
            .filter(|(k, _)| !matches!(k.as_str(), "picture" | "image" | "type" | "kind"))
            .for_each(|(_, v)| scrub_all(v, scrub)),
        _ => {}
    }
}

impl Session {
    pub(crate) fn log(&self, event: Event) {
        let Some(log) = self.log.get() else { return };
        let mut v = serde_json::to_value(event).expect("serialisable");
        scrub_all(&mut v, &|s| self.scrub(s));
        if let Ok(event) = serde_json::from_value(v) {
            log.add(event);
        }
    }

    pub(crate) fn log_steps(&self, steps: &[Step]) {
        if let Some(log) = self.log.get() {
            let steps = steps.iter().map(|s| log.describe(s)).collect();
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
            what += &format!(" {}", log.element(r));
        }
        if let Some(n) = o.id {
            what += &format!(" #{n}");
        }
        for (k, v) in [("find", &o.find), ("path", &o.path)] {
            if let Some(v) = v {
                what += &format!(" {k} {v:?}");
            }
        }
        self.log(Event::Look { what });
    }

    /// Notes what the agent is told. Secrets are hidden in it already.
    pub(crate) fn log_output(&self, out: &ToolOutput) {
        let Some(log) = self.log.get() else { return };
        let text = out.as_text();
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
        let patience = patience.unwrap_or(HELD);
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

impl Engine {
    /// Starts the record of a session, unless there is to be none.
    pub(crate) async fn start_log(self: &Arc<Self>, s: &Session, about: About) {
        let cfg = self.config();
        if cfg.history_days == 0 || cfg.interactive {
            return;
        }
        let vault = match self.vault().await {
            Ok(v) => v,
            // Then there is no account in this session either.
            Err(e) if e.code == Code::VaultLocked => return,
            Err(e) => {
                tracing::warn!("no history: {}", e.message);
                return;
            }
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
        let _ = s.log.set(Log::start(move || vault.journal(), &about, keep));
    }

    async fn journal(self: &Arc<Self>) -> Result<Option<Arc<Journal>>> {
        let dir = self.config().vault.dir.clone();
        if !blocking(move || Ok(airlock_vault::Vault::exists(&dir))).await? {
            return Ok(None);
        }
        let v = self.vault().await?;
        blocking(move || v.journal()).await.map(Some)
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
        let r = r.await?.ok_or_else(missing)?;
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
        Ok(Record {
            entries: entries.collect(),
            health: r.health,
        })
    }

    /// Checks all records. Returns those that are not as they were written.
    pub async fn check_history(self: &Arc<Self>) -> Result<Vec<(String, Health)>> {
        let Some(j) = self.journal().await? else {
            return Ok(Vec::new());
        };
        blocking(move || {
            let mut bad = Vec::new();
            for b in j.books()?.books {
                match j.read(&b.name) {
                    Ok(r) if matches!(r.health, Health::Whole | Health::Open) => {}
                    Ok(r) => bad.push((b.name, r.health)),
                    // Deleted meanwhile.
                    Err(airlock_vault::Error::NotFound(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(bad)
        })
        .await
    }

    /// Deletes the records of all sessions that are closed.
    pub async fn clear_history(self: &Arc<Self>) -> Result<()> {
        match self.journal().await? {
            Some(j) => blocking(move || j.delete(None)).await,
            None => Ok(()),
        }
    }
}
