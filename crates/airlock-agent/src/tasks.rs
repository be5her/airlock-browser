//! All tasks that were given in the app, and what the user can do with them.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use airlock_core::approvals::Answer as Verdict;
use airlock_core::history::Event;
use airlock_core::vault::Vault;
use airlock_core::vault::providers::{Choice, Provider, Providers, Spent};
use airlock_core::{Engine, Pause, Session};
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::watch;

use crate::run::Runner;
use crate::talk::{Halt, Head, Line, Order, Own, State, Talk, now};
use crate::wire::{Client, Endpoint, Kind, Trouble};

/// What a task is doing right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    #[default]
    Quiet,
    /// The browser opens.
    Opening,
    Thinking,
    Acting,
    /// The conversation is being summarized.
    Shortening,
}

/// A provider that did not answer is asked again.
#[derive(Debug, Clone, Serialize)]
pub struct Retry {
    pub trouble: Trouble,
    /// When, in milliseconds since 1970.
    pub at: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(flatten)]
    pub head: Head,
    /// Whether anything can still happen without the user.
    pub live: bool,
    pub paused: bool,
    pub phase: Phase,
    /// The browser session, while there is one.
    pub session: Option<String>,
    /// What the user has written and the model has not read.
    pub waiting: Vec<String>,
    pub retry: Option<Retry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    #[serde(flatten)]
    pub status: Status,
    /// The conversation and all steps, from the line that was asked for.
    pub lines: Vec<Line>,
    pub total: usize,
    /// What the model is writing.
    pub draft: String,
}

pub(crate) struct Inner {
    pub talk: Talk,
    pub session: Option<Arc<Session>>,
    /// How much of the session's record is in the conversation.
    pub taken: usize,
    pub draft: String,
    pub phase: Phase,
    pub retry: Option<Retry>,
    pub mail: Vec<String>,
    pub paused: bool,
    pub stop: Option<&'static str>,
    /// The user wants it to go on after trouble.
    pub again: bool,
    /// The user had the page and has given it back.
    pub given: bool,
    pub live: bool,
    /// Date and time where the user is, for the model.
    pub when: String,
}

impl Inner {
    /// Takes over what has happened in the browser.
    pub fn collect(&mut self) {
        if let Some(s) = &self.session {
            let new = s.entries(self.taken);
            self.taken += new.len();
            if new.iter().any(|e| matches!(e.event, Event::GaveBack)) {
                self.given = true;
                // Whoever gives the page back wants it to go on.
                self.paused = false;
            }
            self.talk.lines.extend(new.into_iter().map(Line::Seen));
        }
    }

    pub fn line(&mut self, own: Own) {
        self.collect();
        self.talk.line(own);
    }

    pub fn state(&mut self, state: State) {
        self.talk.head.state = state;
        self.talk.head.changed = now();
    }

    fn status(&self) -> Status {
        Status {
            head: self.talk.head.clone(),
            live: self.live,
            paused: self.paused,
            phase: self.phase,
            session: self
                .session
                .as_ref()
                .filter(|s| s.is_open())
                .map(|s| s.id.clone()),
            waiting: self.mail.clone(),
            retry: self.retry.clone(),
        }
    }
}

pub(crate) struct Task {
    pub id: String,
    inner: Mutex<Inner>,
    nudge: watch::Sender<()>,
    changed: watch::Sender<u64>,
}

impl Task {
    fn new(talk: Talk, changed: watch::Sender<u64>) -> Arc<Self> {
        Arc::new(Self {
            id: talk.head.id.clone(),
            inner: Mutex::new(Inner {
                talk,
                session: None,
                taken: 0,
                draft: String::new(),
                phase: Phase::Quiet,
                retry: None,
                mail: Vec::new(),
                paused: false,
                stop: None,
                again: false,
                given: false,
                live: false,
                when: String::new(),
            }),
            nudge: watch::Sender::new(()),
            changed,
        })
    }

    pub fn see<T>(&self, look: impl FnOnce(&Inner) -> T) -> T {
        look(&self.inner.lock())
    }

    /// Changes something, and tells everybody who may wait for it.
    pub fn with<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let done = change(&mut self.inner.lock());
        self.nudge.send_replace(());
        self.touch();
        done
    }

    /// Takes over what has happened in the browser.
    pub fn collect(&self) {
        self.inner.lock().collect();
    }

    /// The model has written something. Only the user cares.
    pub fn write(&self, more: &str) {
        self.inner.lock().draft.push_str(more);
        self.touch();
    }

    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    pub fn nudges(&self) -> watch::Receiver<()> {
        self.nudge.subscribe()
    }

    /// Waits until something is so.
    pub async fn until<T>(&self, so: impl Fn(&Inner) -> Option<T>) -> T {
        let mut nudges = self.nudges();
        loop {
            if let Some(t) = self.see(&so) {
                return t;
            }
            // The sender is ours, so it cannot be gone.
            let _ = nudges.changed().await;
        }
    }
}

/// How often and after how long a provider is asked again.
const RETRIES: [u64; 8] = [1, 2, 4, 8, 16, 30, 60, 60];

pub struct Tasks {
    engine: Mutex<Arc<Engine>>,
    /// The engine is being replaced, so nobody may open a browser with it.
    moving: watch::Sender<bool>,
    pub(crate) client: Client,
    /// In the order in which they were started.
    all: Mutex<Vec<Arc<Task>>>,
    changed: watch::Sender<u64>,
    pub(crate) retries: Vec<Duration>,
    /// Providers that do not work at the moment, by id.
    troubles: Mutex<BTreeMap<String, Trouble>>,
    /// The language of the app, when it is not English.
    language: Mutex<Option<&'static str>>,
}

/// Something the user has to change before it works, in words for them.
pub type Problem = String;

impl Tasks {
    pub fn new(engine: Arc<Engine>) -> Arc<Self> {
        Self::with(
            engine,
            Client::new(),
            RETRIES.map(Duration::from_secs).into(),
        )
    }

    /// The same without the long breaks, for tests.
    #[doc(hidden)]
    pub fn hasty(engine: Arc<Engine>, tries: usize) -> Arc<Self> {
        let client = Client::hasty(Duration::from_secs(60));
        Self::with(engine, client, vec![Duration::from_millis(5); tries])
    }

    fn with(engine: Arc<Engine>, client: Client, retries: Vec<Duration>) -> Arc<Self> {
        Arc::new(Self {
            engine: Mutex::new(engine),
            moving: watch::Sender::new(false),
            client,
            all: Mutex::default(),
            changed: watch::Sender::new(0),
            retries,
            troubles: Mutex::default(),
            language: Mutex::default(),
        })
    }

    pub fn engine(&self) -> Arc<Engine> {
        self.engine.lock().clone()
    }

    /// Tells the models of new tasks which language the app is in, by its English name.
    pub fn speak(&self, language: Option<&'static str>) {
        *self.language.lock() = language;
    }

    pub(crate) fn language(&self) -> Option<&'static str> {
        *self.language.lock()
    }

    /// The engine is about to be shut down. Until there is another one, no task opens a browser.
    pub fn hold(&self) {
        self.moving.send_replace(true);
    }

    /// Settings have changed. Running tasks open a new browser with their next step.
    pub fn use_engine(&self, engine: Arc<Engine>) {
        *self.engine.lock() = engine;
        self.moving.send_replace(false);
    }

    /// The engine to open a browser with, once there is one.
    pub(crate) async fn settled(&self) -> Arc<Engine> {
        // The sender is ours, so it cannot be gone.
        let _ = self.moving.subscribe().wait_for(|m| !m).await;
        self.engine()
    }

    /// Notes whether a provider works.
    pub(crate) fn provider_did(&self, id: &str, trouble: Option<&Trouble>) {
        let changed = {
            let mut all = self.troubles.lock();
            match trouble {
                Some(t) => {
                    let old = all.insert(id.into(), t.clone());
                    old.is_none_or(|o| o.kind != t.kind)
                }
                None => all.remove(id).is_some(),
            }
        };
        if changed {
            self.changed.send_modify(|n| *n += 1);
        }
    }

    /// Providers that did not work the last time, by id, and why.
    pub fn troubles(&self) -> BTreeMap<String, Trouble> {
        self.troubles.lock().clone()
    }

    /// The user has changed something about a provider, so what was wrong may not be any more.
    pub fn forget_trouble(&self, id: &str) {
        self.provider_did(id, None);
    }

    /// Changes whenever something about any task does.
    pub fn changed(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Asks the vault, off the threads that must not wait.
    pub(crate) async fn vault<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&Vault) -> airlock_core::vault::Result<T> + Send + 'static,
    ) -> Result<T, Problem> {
        let vault = self.engine().vault().await.map_err(|e| e.message)?;
        let done = tokio::task::spawn_blocking(move || ask(&vault)).await;
        done.map_err(|_| "the vault did not answer".to_string())?
            .map_err(|e| e.to_string())
    }

    pub async fn providers(&self) -> Result<Providers, Problem> {
        self.vault(Vault::providers).await
    }

    /// Where a provider is and its key, for as long as they are used.
    pub async fn endpoint(&self, p: &Provider) -> Result<Endpoint, Problem> {
        let (wire, url, p) = (p.wire, p.url.clone(), p.clone());
        let key = self.vault(move |v| v.provider_key(&p)).await?;
        Ok(Endpoint { wire, url, key })
    }

    /// Tries out a provider by asking for its models.
    pub async fn test(
        &self,
        e: &Endpoint,
    ) -> Result<Vec<airlock_core::vault::providers::Model>, Trouble> {
        self.client.models(e).await
    }

    fn get(&self, id: &str) -> Option<Arc<Task>> {
        self.all.lock().iter().find(|t| t.id == id).cloned()
    }

    /// Tasks that are running, or have ended and were not put away yet.
    pub fn list(&self) -> Vec<Status> {
        self.all
            .lock()
            .iter()
            .map(|t| t.see(Inner::status))
            .collect()
    }

    /// The task that a browser session belongs to, and what its agent has written last.
    pub fn last_words(&self, session: &str) -> Option<String> {
        let all = self.all.lock();
        all.iter().find_map(|t| {
            t.see(|i| {
                i.session.as_ref().filter(|s| s.id == session)?;
                let said = i.talk.last_answer().map(|a| a.text.trim().to_string());
                said.filter(|s| !s.is_empty())
            })
        })
    }

    /// What the agent of a task has written to the user last.
    pub fn last_report(&self, id: &str) -> Option<String> {
        self.get(id)?.see(|i| {
            i.talk.lines.iter().rev().find_map(|l| match l {
                Line::Seen(e) => match &e.event {
                    Event::Said { text } => Some(text.clone()),
                    _ => None,
                },
                Line::Own(_) => None,
            })
        })
    }

    /// All conversations there are, latest first.
    pub async fn heads(&self) -> Result<Vec<Head>, Problem> {
        let stored = self.vault(Vault::talks).await?;
        let mut all: Vec<Head> = self
            .all
            .lock()
            .iter()
            .map(|t| t.see(|i| i.talk.head.clone()))
            .collect();
        for (id, raw) in stored {
            if all.iter().any(|h| h.id == id) {
                continue;
            }
            // One that a later version wrote is left alone.
            if let Ok(mut h) = serde_json::from_slice::<Head>(&raw) {
                cut_off(&mut h);
                all.push(h);
            }
        }
        all.sort_by_key(|h| std::cmp::Reverse(h.changed));
        Ok(all)
    }

    async fn load(&self, id: &str) -> Result<Talk, Problem> {
        let gone = || "This conversation is not there any more".to_string();
        let owned = id.to_string();
        let raw = self
            .vault(move |v| v.talk(&owned))
            .await?
            .ok_or_else(gone)?;
        let mut talk: Talk = serde_json::from_slice(&raw).map_err(|_| gone())?;
        cut_off(&mut talk.head);
        Ok(talk)
    }

    /// A task with its conversation from one line on, whether it runs or not.
    pub async fn view(&self, id: &str, from: usize) -> Result<View, Problem> {
        let task = match self.get(id) {
            Some(t) => t,
            None => Task::new(self.load(id).await?, watch::Sender::new(0)),
        };
        let mut i = task.inner.lock();
        i.collect();
        Ok(View {
            status: i.status(),
            lines: i.talk.lines.get(from..).unwrap_or_default().to_vec(),
            total: i.talk.lines.len(),
            draft: i.draft.clone(),
        })
    }

    /// Starts a task. `when` is the date and time where the user is, in words.
    pub async fn start(self: &Arc<Self>, order: Order, when: &str) -> Result<String, Problem> {
        if order.text.trim().is_empty() {
            return Err("Write what should be done".into());
        }
        let all = self.providers().await?;
        let model = all.model(&order.model).ok_or("Choose an AI model first")?;
        let id = format!("{:016x}", rand::random::<u64>());
        let text = order.text.trim().to_string();
        let task = Task::new(
            Talk::new(id.clone(), order, model.name.clone()),
            self.changed.clone(),
        );
        self.all.lock().push(task.clone());
        self.launch(&task, |i| {
            i.mail.push(text);
            i.when = when.into();
        });
        Ok(id)
    }

    /// Writes to the agent. A task that is over goes on with it. A question that is open
    /// counts as declined, since the agent is to do this instead.
    pub async fn tell(self: &Arc<Self>, id: &str, text: &str, when: &str) -> Result<(), Problem> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err("There is nothing to send".into());
        }
        let task = match self.get(id) {
            Some(t) => t,
            None => {
                let talk = self.load(id).await?;
                let mut all = self.all.lock();
                // Somebody else may have been faster.
                if let Some(t) = all.iter().find(|t| t.id == id) {
                    t.clone()
                } else {
                    let t = Task::new(talk, self.changed.clone());
                    all.push(t.clone());
                    t
                }
            }
        };
        let session = task.with(|i| {
            if !i.live {
                return None;
            }
            i.mail.push(text.clone());
            i.again |= matches!(i.talk.head.state, State::Stopped { .. });
            Some((i.session.clone(), i.paused))
        });
        match session {
            Some((Some(s), paused)) => {
                if !s.info().user {
                    let approvals = self.engine().config().approvals.clone();
                    for q in approvals.pending() {
                        if q.question.session == s.id {
                            approvals.answer(q.id, Verdict::Deny);
                        }
                    }
                }
                if paused {
                    // What it holds back now it is not going to do.
                    s.set_pause(Pause::Refuse);
                }
            }
            Some((None, _)) => {}
            None => self.launch(&task, |i| {
                i.mail.push(text);
                i.when = when.into();
            }),
        }
        Ok(())
    }

    fn launch(self: &Arc<Self>, task: &Arc<Task>, prepare: impl FnOnce(&mut Inner)) {
        let begin = task.with(|i| {
            prepare(i);
            if std::mem::replace(&mut i.live, true) {
                return false;
            }
            i.stop = None;
            i.again = false;
            i.paused = false;
            i.talk.mend();
            i.state(State::Working);
            true
        });
        if begin {
            tokio::spawn(Runner::new(self.clone(), task.clone()).run());
        }
    }

    pub fn pause(&self, id: &str, pause: bool) {
        let Some(task) = self.get(id) else { return };
        let session = task.with(|i| {
            i.paused = pause;
            i.session.clone()
        });
        if let Some(s) = session {
            s.set_pause(if pause { Pause::Hold } else { Pause::Off });
        }
    }

    /// Goes on after trouble, with another model if one is given.
    pub async fn again(&self, id: &str, model: Option<Choice>) -> Result<(), Problem> {
        if let Some(c) = model {
            self.set_model(id, c).await?;
        }
        if let Some(t) = self.get(id) {
            t.with(|i| i.again = true);
        }
        Ok(())
    }

    /// Goes on with another model from the next answer on.
    pub async fn set_model(&self, id: &str, model: Choice) -> Result<(), Problem> {
        let all = self.providers().await?;
        let found = all
            .model(&model)
            .ok_or("This model is not there any more")?;
        let name = found.name.clone();
        if let Some(t) = self.get(id) {
            t.with(|i| {
                if i.talk.head.order.model != model {
                    i.talk.head.order.model = model;
                    i.talk.head.model.clone_from(&name);
                    i.line(Own::Model { name });
                }
            });
        }
        Ok(())
    }

    /// Ends a task where it is, and waits until its browser is closed. The conversation stays.
    pub async fn end(&self, id: &str, why: &'static str) {
        let Some(task) = self.get(id) else { return };
        task.with(|i| i.stop = i.stop.or(Some(why)));
        let over = task.until(|i| (!i.live).then_some(()));
        // An account may take a while to save.
        let _ = tokio::time::timeout(Duration::from_secs(40), over).await;
    }

    pub async fn end_all(&self, why: &'static str) {
        let ids: Vec<_> = self.all.lock().iter().map(|t| t.id.clone()).collect();
        let mut ending = tokio::task::JoinSet::new();
        for t in ids.iter().filter_map(|id| self.get(id)) {
            t.with(|i| i.stop = i.stop.or(Some(why)));
            ending.spawn(async move { t.until(|i| (!i.live).then_some(())).await });
        }
        let _ = tokio::time::timeout(Duration::from_secs(40), ending.join_all()).await;
    }

    /// Puts tasks away that are over. They stay among the conversations.
    pub fn put_away(&self, id: Option<&str>) {
        let over = |t: &Arc<Task>| t.see(|i| !i.live && i.talk.head.state.is_over());
        self.all
            .lock()
            .retain(|t| !(over(t) && id.is_none_or(|id| t.id == id)));
        self.changed.send_modify(|n| *n += 1);
    }

    /// Deletes a conversation that is over.
    pub async fn remove(&self, id: &str) -> Result<(), Problem> {
        self.end(id, "you deleted it").await;
        self.put_away(Some(id));
        let id = id.to_string();
        self.vault(move |v| v.remove_talk(&id)).await
    }

    /// Notes what was spent, so that the settings can show it.
    pub(crate) async fn spend(&self, provider: String, usd: f64, tokens: u64) {
        let month = month_of(now());
        let noted = self.vault(move |v| {
            v.edit_providers(|all| {
                let Some(p) = all.list.iter_mut().find(|p| p.id == provider) else {
                    return;
                };
                let s = p.spent.get_or_insert_default();
                if s.month != month {
                    *s = Spent {
                        month,
                        ..Spent::default()
                    };
                }
                s.usd += usd;
                s.tokens += tokens;
            })
        });
        if let Err(e) = noted.await {
            tracing::warn!("what was spent could not be noted: {e}");
        }
    }

    /// The provider and the model of a choice.
    pub(crate) async fn chosen(
        &self,
        c: &Choice,
    ) -> Result<(Provider, airlock_core::vault::providers::Model, Endpoint), Trouble> {
        let odd = |e: Problem| Trouble::new(Kind::Odd, e);
        let all = self.providers().await.map_err(odd)?;
        let gone = || {
            Trouble::new(
                Kind::ModelGone,
                "This model is not set up in Airlock any more.",
            )
        };
        let p = all.get(&c.provider).ok_or_else(gone)?;
        let m = p.models.iter().find(|m| m.id == c.model).ok_or_else(gone)?;
        let e = self.endpoint(p).await.map_err(odd)?;
        Ok((p.clone(), m.clone(), e))
    }

    /// Whether anybody wants to come back to a conversation later.
    pub(crate) fn keeps(&self) -> bool {
        self.engine().config().history_days > 0
    }
}

/// A stored task that was at work when Airlock stopped.
fn cut_off(h: &mut Head) {
    if !h.state.is_over() {
        h.state = State::Ended {
            why: "Airlock was closed".into(),
        };
    }
}

pub(crate) fn halted(h: Halt) -> State {
    State::Stopped { halt: h }
}

/// Such as "2026-05", for a time in seconds since 1970.
fn month_of(secs: u64) -> String {
    // Days from 1 March 0000, so that a leap day is the last one of its year.
    let days = secs / 86_400 + 719_468;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let (year, month) = match month < 10 {
        true => (year, month + 3),
        false => (year + 1, month - 9),
    };
    format!("{}-{month:02}", year + days / 146_097 * 400)
}

#[cfg(test)]
mod tests {
    use super::month_of;

    #[test]
    fn months_are_right_also_around_leap_days() {
        for (secs, want) in [
            (0, "1970-01"),
            (951_782_399, "2000-02"),
            (951_868_800, "2000-03"),
            (1_798_675_200, "2026-12"),
            (1_798_761_600, "2027-01"),
            (1_835_395_200, "2028-02"),
            (1_835_481_600, "2028-03"),
        ] {
            assert_eq!(month_of(secs), want, "{secs}");
        }
    }
}
