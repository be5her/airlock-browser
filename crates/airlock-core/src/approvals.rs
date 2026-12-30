//! Questions to the user, and their answers.
//!
//! The queue lives in the process that shows it. Agents reach that process through a
//! channel that carries tool calls only, so no agent can answer its own question.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::guard::Kind;

/// How long a question stays open, and an answer stays valid, when nobody waits for
/// it any more. A repeated step finds either.
const KEPT: Duration = Duration::from_secs(10 * 60);
const ANSWER_KEPT: Duration = Duration::from_secs(2 * 60);
/// Open questions of one session. Nobody reads more.
const MOST: usize = 24;

/// What the user is asked. Everything in `page` was written by the website.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub session: String,
    pub account: Option<String>,
    /// The agent's own words about what the session is for.
    pub goal: String,
    /// The agent's name for itself.
    pub agent: Option<String>,
    /// The task it works on, if that was given in the app.
    pub task: Option<String>,
    pub kind: Option<Kind>,
    /// What the agent is doing, in our words.
    pub action: String,
    pub host: String,
    /// The site around it, when this is about a frame of another site.
    pub inside: Option<String>,
    pub url: String,
    /// The agent's words, when it asks for something itself.
    pub message: Option<String>,
    pub page: PageSays,
    /// Files to be uploaded, by full path.
    pub files: Vec<FileInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageSays {
    /// Name of the element, or the request.
    pub label: String,
    /// What the form contains, field by field.
    pub fields: Vec<(String, String)>,
    /// Text around the element, such as the row a button is in.
    pub context: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileInfo {
    pub path: String,
    pub size: u64,
}

/// The page at the moment of the question.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Picture {
    /// JPEG, base64.
    pub data: String,
    /// Where the step would happen, as fractions of width and height.
    pub spot: Option<(f64, f64)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pending {
    pub id: u64,
    /// Seconds since 1970.
    pub asked: u64,
    /// Whether the agent is still waiting. If not, it has to repeat the step.
    pub waiting: bool,
    /// If not, the seconds for which it can still be answered.
    pub left: Option<u64>,
    #[serde(flatten)]
    pub question: Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    AllowOnce,
    /// Also everything else of this kind on this site, until the session ends.
    AllowSession,
    Deny,
}

/// How a question ended for whoever asked it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Allowed,
    Denied,
    /// No answer yet. Asking the same again continues where this left off.
    Unanswered,
    /// There is nobody to ask.
    NobodyThere,
}

struct Entry {
    question: Question,
    key: String,
    made: Instant,
    asked: u64,
    picture: Option<Picture>,
    waiting: usize,
    answer: watch::Sender<Option<Answer>>,
    answered: Option<Instant>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    entries: BTreeMap<u64, Entry>,
    standing: HashSet<(String, Kind, String)>,
}

pub struct Approvals {
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
    listeners: AtomicUsize,
    locked_out: AtomicBool,
}

/// Keeps the queue answerable for as long as it lives.
pub struct Listener {
    approvals: Arc<Approvals>,
    pub changed: watch::Receiver<u64>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.approvals.listeners.fetch_sub(1, Ordering::SeqCst);
    }
}

impl std::fmt::Debug for Approvals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Approvals")
    }
}

impl Approvals {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
            changed: watch::Sender::new(0),
            listeners: AtomicUsize::new(0),
            locked_out: AtomicBool::new(false),
        })
    }

    /// Announces that somebody will answer. Until then every question is refused.
    pub fn listen(self: &Arc<Self>) -> Listener {
        self.listeners.fetch_add(1, Ordering::SeqCst);
        Listener {
            approvals: self.clone(),
            changed: self.changed.subscribe(),
        }
    }

    pub fn anybody_there(&self) -> bool {
        self.listeners.load(Ordering::SeqCst) > 0
    }

    /// An agent wanted an account while the vault was locked.
    pub(crate) fn locked_out(&self) {
        self.locked_out.store(true, Ordering::SeqCst);
        self.touch();
    }

    /// Whether that has happened since the last call.
    pub fn take_locked_out(&self) -> bool {
        self.locked_out.swap(false, Ordering::SeqCst)
    }

    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Changes with every question and answer. Unlike [`Self::listen`] it does not promise that
    /// somebody is there to answer.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Open questions, oldest first.
    pub fn pending(&self) -> Vec<Pending> {
        let mut st = self.inner.lock();
        st.expire();
        st.entries
            .iter()
            .filter(|(_, e)| e.answered.is_none())
            .map(|(id, e)| Pending {
                id: *id,
                asked: e.asked,
                waiting: e.waiting > 0,
                left: (e.waiting == 0).then(|| KEPT.saturating_sub(e.made.elapsed()).as_secs()),
                question: e.question.clone(),
            })
            .collect()
    }

    pub fn picture(&self, id: u64) -> Option<Picture> {
        self.inner.lock().entries.get(&id)?.picture.clone()
    }

    /// Returns false when the question is gone.
    pub fn answer(&self, id: u64, answer: Answer) -> bool {
        let mut st = self.inner.lock();
        st.expire();
        let Some(e) = st.entries.get_mut(&id).filter(|e| e.answered.is_none()) else {
            return false;
        };
        e.answered = Some(Instant::now());
        e.answer.send_replace(Some(answer));
        let standing = (answer == Answer::AllowSession)
            .then(|| {
                let kind = e.question.kind.filter(|k| k.repeats())?;
                Some((e.question.session.clone(), kind, e.question.host.clone()))
            })
            .flatten();
        st.standing.extend(standing);
        drop(st);
        self.touch();
        true
    }

    /// Whether the user has already agreed to this kind of thing here.
    pub fn stands(&self, session: &str, kind: Kind, host: &str) -> bool {
        kind.repeats()
            && self
                .inner
                .lock()
                .standing
                .contains(&(session.to_string(), kind, host.to_string()))
    }

    /// Whether the same question is already open or answered.
    pub fn known(&self, session: &str, key: &str) -> bool {
        let mut st = self.inner.lock();
        st.expire();
        st.entries
            .values()
            .any(|e| e.key == key && e.question.session == session)
    }

    /// Asks, and waits up to `patience`. `key` identifies the question: a step that is
    /// repeated after its caller gave up picks up the answer given meanwhile.
    pub async fn ask(
        &self,
        question: Question,
        key: String,
        picture: Option<Picture>,
        patience: Duration,
    ) -> Outcome {
        let until = Instant::now() + patience;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let ask = self.ask_once(question.clone(), key.clone(), picture.clone(), left);
            if let Some(o) = ask.await {
                return o;
            }
        }
    }

    /// `None` when the answer went to somebody else who asked the same.
    async fn ask_once(
        &self,
        question: Question,
        key: String,
        picture: Option<Picture>,
        patience: Duration,
    ) -> Option<Outcome> {
        if let Some(k) = question.kind
            && self.stands(&question.session, k, &question.host)
        {
            return Some(Outcome::Allowed);
        }
        if !self.anybody_there() {
            return Some(Outcome::NobodyThere);
        }
        let (id, mut answer) = {
            let mut st = self.inner.lock();
            st.expire();
            let open = st
                .entries
                .iter()
                .find(|(_, e)| e.key == key && e.question.session == question.session)
                .map(|(id, _)| *id);
            if open.is_none() && !st.make_room(&question.session) {
                return Some(Outcome::Denied);
            }
            let id = open.unwrap_or_else(|| {
                st.next += 1;
                let id = st.next;
                st.entries.insert(
                    id,
                    Entry {
                        question,
                        key,
                        made: Instant::now(),
                        asked: SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs()),
                        picture,
                        waiting: 0,
                        answer: watch::Sender::new(None),
                        answered: None,
                    },
                );
                id
            });
            let e = st.entries.get_mut(&id).expect("inserted above");
            e.waiting += 1;
            (id, e.answer.subscribe())
        };
        // Also when the caller is cancelled.
        struct Waiting<'a>(&'a Approvals, u64);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                if let Some(e) = self.0.inner.lock().entries.get_mut(&self.1) {
                    e.waiting -= 1;
                }
                self.0.touch();
            }
        }
        let waiting = Waiting(self, id);
        self.touch();
        let got = tokio::time::timeout(patience, answer.wait_for(Option::is_some)).await;
        let got = match got {
            Ok(Ok(a)) => *a,
            // The session ended.
            Ok(Err(_)) => Some(Answer::Deny),
            Err(_) => None,
        };
        // Once means once, however many asked the same.
        let mine = got.is_some() && self.inner.lock().entries.remove(&id).is_some();
        drop(waiting);
        match got {
            Some(Answer::Deny) => Some(Outcome::Denied),
            Some(Answer::AllowOnce) if !mine => None,
            Some(_) => Some(Outcome::Allowed),
            None => Some(Outcome::Unanswered),
        }
    }

    /// Withdraws a question that nobody waits for any more, and an answer to it.
    pub(crate) fn withdraw(&self, session: &str, key: &str) {
        let mut st = self.inner.lock();
        st.entries
            .retain(|_, e| e.waiting > 0 || e.key != key || e.question.session != session);
        drop(st);
        self.touch();
    }

    /// Withdraws what a session asked and forgets what it was allowed.
    pub(crate) fn session_closed(&self, session: &str) {
        let mut st = self.inner.lock();
        st.entries.retain(|_, e| e.question.session != session);
        st.standing.retain(|(s, ..)| s != session);
        drop(st);
        self.touch();
    }
}

impl Inner {
    /// Drops the oldest abandoned question if there are too many. Returns false if
    /// all are being waited for.
    fn make_room(&mut self, session: &str) -> bool {
        let mut own = self
            .entries
            .iter()
            .filter(|(_, e)| e.question.session == session);
        if own.clone().count() < MOST {
            return true;
        }
        let old = own.find(|(_, e)| e.waiting == 0).map(|(id, _)| *id);
        old.is_some_and(|id| self.entries.remove(&id).is_some())
    }

    fn expire(&mut self) {
        self.entries.retain(|_, e| {
            e.waiting > 0
                || match e.answered {
                    Some(t) => t.elapsed() < ANSWER_KEPT,
                    None => e.made.elapsed() < KEPT,
                }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(kind: Kind) -> Question {
        Question {
            session: "s1".into(),
            host: "a.b".into(),
            kind: Some(kind),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn answers_reach_whoever_asked_or_asks_again() {
        const LONG: Duration = Duration::from_secs(5);
        const SHORT: Duration = Duration::from_millis(5);
        let a = Approvals::new();
        let ask = |kind, wait| a.ask(question(kind), format!("{kind:?}"), None, wait);
        assert_eq!(ask(Kind::Send, LONG).await, Outcome::NobodyThere);
        let mut l = a.listen();
        l.changed.mark_unchanged();
        let (got, _) = tokio::join!(ask(Kind::Send, LONG), async {
            l.changed.changed().await.unwrap();
            let p = a.pending();
            assert!(p[0].waiting);
            assert!(a.answer(p[0].id, Answer::AllowOnce));
        });
        assert_eq!(got, Outcome::Allowed);

        // Nobody waits any more, but the question stays and so does the answer. Once.
        assert_eq!(ask(Kind::Send, SHORT).await, Outcome::Unanswered);
        let p = a.pending();
        assert!(p.len() == 1 && !p[0].waiting);
        assert!(a.answer(p[0].id, Answer::AllowOnce));
        assert!(!a.answer(p[0].id, Answer::Deny));
        assert_eq!(ask(Kind::Send, SHORT).await, Outcome::Allowed);
        assert_eq!(ask(Kind::Send, SHORT).await, Outcome::Unanswered);

        // One yes is for one of those who asked the same.
        a.answer(a.pending()[0].id, Answer::Deny);
        assert_eq!(ask(Kind::Send, SHORT).await, Outcome::Denied);
        let (one, two, ()) = tokio::join!(
            ask(Kind::Send, Duration::from_millis(200)),
            ask(Kind::Send, Duration::from_millis(200)),
            async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                assert!(a.answer(a.pending()[0].id, Answer::AllowOnce));
            }
        );
        assert!([one, two].contains(&Outcome::Allowed), "{one:?} {two:?}");
        assert!([one, two].contains(&Outcome::Unanswered), "{one:?} {two:?}");

        // For the session, but only this kind.
        assert!(a.answer(a.pending()[0].id, Answer::AllowSession));
        assert_eq!(ask(Kind::Send, SHORT).await, Outcome::Allowed);
        assert_eq!(ask(Kind::Send, SHORT).await, Outcome::Allowed);
        assert_eq!(ask(Kind::Payment, SHORT).await, Outcome::Unanswered);
        a.session_closed("s1");
        assert!(a.pending().is_empty() && !a.stands("s1", Kind::Send, "a.b"));
        // A flood pushes out what nobody waits for any more.
        for i in 0..100 {
            a.ask(question(Kind::Send), format!("{i}"), None, Duration::ZERO)
                .await;
        }
        assert_eq!(a.pending().len(), MOST);
        drop(l);
        assert_eq!(ask(Kind::Send, LONG).await, Outcome::NobodyThere);
    }
}
