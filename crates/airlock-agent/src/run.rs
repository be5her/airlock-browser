//! The loop that does a task: ask the model, do what it wants in the browser, tell it what
//! came of it, until it is finished or needs the user.
//!
//! It only goes by what the conversation says. So wherever a task is ended, it can go on
//! from there later.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use airlock_core::{OpenOptions, Pause, Session, ToolOutput, Toolbox, parse_web_url};
use serde_json::{Value, json};

use crate::price;
use crate::prompt::{self, SUMMARIZE, SYSTEM, no_note, note};
use crate::talk::{Halt, Own, State, Talk, now_ms};
use crate::tasks::{Inner, Phase, Retry, Task, Tasks, halted};
use crate::wire::{Answer, Ask, Call, Image, Kind, Reply, Stop, Told, Tool, Trouble, Turn, Usage};

/// How long a step waits for the user. There is nobody here whose call could run out.
const PATIENCE: Duration = Duration::from_secs(24 * 60 * 60);
/// The conversation is summarized when it is longer than this, in tokens. Models get worse
/// and slower long before they are full.
const LONG: u64 = 150_000;
/// For models that do not say how much they can read.
const LONG_UNKNOWN: u64 = 100_000;
/// Answers without a word from the user, after which it asks whether to go on.
const MOST_ANSWERS: u32 = 250;
const SAVE_EVERY: Duration = Duration::from_secs(10);

const GAVE_BACK: &str = "The user took over the page and has given it back. It may look different \
now, so look at it before you go on.";
const REOPENED: &str = "The browser was closed and has been opened again, where it was. Refs from \
before are gone, and so is what was typed but not saved. Look at the page before you go on.";

pub struct Runner {
    tasks: Arc<Tasks>,
    task: Arc<Task>,
    toolbox: Option<Toolbox>,
    tools: Vec<Tool>,
    /// What Airlock has to say to the model next.
    notes: Vec<String>,
    /// Failed attempts in a row.
    tries: usize,
    /// Answers since the user has written something.
    answers: u32,
    /// Answers without any content in a row.
    empty: u32,
    /// Whether the last attempt was already with a summary.
    shortened: bool,
    saved: Instant,
    owed: Option<(String, f64, u64)>,
}

fn text_of(o: &ToolOutput) -> (String, Option<Image>) {
    let image = o
        .content
        .iter()
        .find(|c| c["type"] == "image")
        .map(|c| Image {
            mime: c["mimeType"].as_str().unwrap_or("image/png").into(),
            data: c["data"].as_str().unwrap_or_default().into(),
        });
    (o.as_text(), image)
}

impl Runner {
    pub fn new(tasks: Arc<Tasks>, task: Arc<Task>) -> Self {
        Self {
            tasks,
            task,
            toolbox: None,
            tools: Vec::new(),
            notes: Vec::new(),
            tries: 0,
            answers: 0,
            empty: 0,
            shortened: false,
            saved: Instant::now(),
            owed: None,
        }
    }

    pub async fn run(mut self) {
        let task = self.task.clone();
        loop {
            let stopped = tokio::select! {
                biased;
                why = task.until(|i| i.stop) => Some(why),
                () = self.work() => None,
            };
            let session = task.with(|i| {
                i.collect();
                i.draft.clear();
                i.retry = None;
                i.phase = Phase::Quiet;
                match stopped {
                    Some(why) => {
                        i.mail.clear();
                        i.state(State::Ended { why: why.into() });
                    }
                    None => i.state(State::Finished),
                }
                i.session.clone()
            });
            if let (Some(s), Some(t)) = (session, self.toolbox.take()) {
                let why = stopped.unwrap_or("the agent was done");
                let _ = t.engine().close_because(&s.id, why).await;
            }
            task.with(|i| {
                i.collect();
                i.session = None;
                if stopped.is_none() {
                    i.line(Own::Finished);
                }
            });
            self.save().await;
            let over = task.with(|i| {
                // The user may have written something in the meantime.
                let more = !i.mail.is_empty() && i.stop.is_none();
                if more {
                    i.state(State::Working);
                }
                i.live = more;
                !more
            });
            if over {
                return;
            }
        }
    }

    fn session(&self) -> Option<Arc<Session>> {
        self.task.see(|i| i.session.clone())
    }

    /// Waits until something is so and the page is not in the user's hands. Returns false if
    /// they have given it back meanwhile, since everything may be different then.
    async fn wait(&self, so: impl Fn(&Inner) -> bool) -> bool {
        let mut nudges = self.task.nudges();
        loop {
            let session = self.session();
            let mut grow = session.as_ref().map(|s| s.entries_grow());
            let steering = session.is_some_and(|s| s.is_open() && s.info().user);
            self.task.collect();
            let (given, so) = self.task.see(|i| (i.given, so(i)));
            if !steering && (given || so) {
                return !given;
            }
            let grown = async {
                if let Some(g) = &mut grow
                    && g.changed().await.is_ok()
                {
                    return;
                }
                std::future::pending().await
            };
            tokio::select! {
                _ = nudges.changed() => {}
                () = grown => {}
            }
        }
    }

    /// Returns when the task is finished.
    async fn work(&mut self) {
        let task = self.task.clone();
        loop {
            self.wait(|_| true).await;
            let given = task.with(|i| {
                let given = std::mem::take(&mut i.given);
                if given {
                    // These were meant for the page as it was.
                    for c in i.talk.open_calls() {
                        i.talk
                            .result(&c, "Not done. The user took over the page first.", true);
                    }
                    i.talk.hand_over();
                }
                given
            });
            if given {
                self.notes.push(GAVE_BACK.into());
            }
            enum Next {
                Calls,
                User,
                Model,
            }
            let next = task.see(|i| match i.talk.turns.last().map(|t| &**t) {
                Some(Turn::Answer(a)) if !a.calls.is_empty() => Next::Calls,
                Some(Turn::Told(_)) => Next::Model,
                _ => Next::User,
            });
            let words = !self.notes.is_empty();
            match next {
                Next::Calls => {
                    if self.calls().await {
                        return;
                    }
                }
                Next::User => {
                    let has = |i: &Inner| words || !i.mail.is_empty() || i.talk.turns.is_empty();
                    if !task.see(has) {
                        task.with(|i| i.state(State::Idle));
                        self.save().await;
                        let on = self.wait(has).await;
                        task.with(|i| i.state(State::Working));
                        if !on {
                            continue;
                        }
                    }
                    if self.open().await {
                        self.deliver().await;
                    }
                }
                Next::Model => {
                    // Paused, it still answers the user, but does not go on by itself.
                    let may = |i: &Inner| {
                        !i.paused || words || !i.mail.is_empty() || i.talk.unread_words()
                    };
                    if self.wait(may).await && self.open().await {
                        self.deliver().await;
                        self.ask().await;
                    }
                }
            }
        }
    }

    /// Makes sure that there is a browser. Returns false if the conversation has changed
    /// because of it, so that what comes next has to be found out again.
    async fn open(&mut self) -> bool {
        let engine = self.tasks.settled().await;
        if let (Some(s), Some(t)) = (self.session(), &self.toolbox)
            && Arc::ptr_eq(t.engine(), &engine)
            && s.is_open()
            && engine.session(&s.id).await.is_ok()
        {
            return true;
        }
        let task = self.task.clone();
        let (order, first, place) = task.with(|i| {
            i.collect();
            i.phase = Phase::Opening;
            (
                i.talk.head.order.clone(),
                i.talk.turns.is_empty(),
                i.talk.place.clone(),
            )
        });
        let model = task.see(|i| i.talk.head.model.clone());
        let account = match &order.account {
            Some(name) => match engine.accounts().await {
                Ok(all) => all.into_iter().find(|a| a.alias.eq_ignore_ascii_case(name)),
                Err(e) => return self.no_browser(&e).await,
            },
            None => None,
        };
        let start = place.or_else(|| {
            let typed = order.url.clone().filter(|u| !u.trim().is_empty());
            typed.or_else(|| Some(account.as_ref()?.home.clone()))
        });
        let start = match start.as_deref().map(parse_web_url).transpose() {
            Ok(u) => u,
            Err(e) => return self.no_browser(&e).await,
        };
        let toolbox = Toolbox::new(engine.clone());
        let opened = toolbox
            .open_session(OpenOptions {
                goal: task.see(|i| i.talk.head.name.clone()),
                account: order.account.clone(),
                read_only: order.copy,
                url: start.clone(),
                limit: Some(order.guard),
                patience: Some(PATIENCE),
                agent: Some(model),
                task: Some(task.id.clone()),
                ..Default::default()
            })
            .await;
        let s = match opened {
            Ok(s) => s,
            Err(e) => return self.no_browser(&e).await,
        };
        if !Arc::ptr_eq(&engine, &self.tasks.settled().await) {
            // It was replaced meanwhile. Nobody else is going to close what was opened in it.
            engine.shutdown().await;
            return false;
        }
        self.tools = prompt::tools(&toolbox);
        self.toolbox = Some(toolbox);
        let guard = s.info().guard.unwrap_or(order.guard);
        task.with(|i| {
            i.taken = 0;
            i.session = Some(s.clone());
            if i.paused {
                s.set_pause(Pause::Hold);
            }
            i.talk.fits(frame(&self.tools));
        });
        if first {
            let mut about = vec![format!("It is {}.", task.see(|i| i.when.clone()))];
            about.push(match &account {
                Some(a) => format!(
                    "The session has the user's account {:?}, for {}.",
                    a.alias,
                    a.sites.join(", ")
                ),
                None => "The session has no account, so nothing is signed in.".into(),
            });
            if order.copy {
                about.push("It is a copy that cannot change anything.".into());
            }
            about.push(prompt::allowed(guard).into());
            if !order.files.is_empty() {
                let names = attached(&order.files)
                    .map(|(n, _)| format!("{n:?}"))
                    .collect::<Vec<_>>();
                about.push(format!(
                    "The user has attached these files. For upload, give their names as they are here: {}.",
                    names.join(", ")
                ));
            }
            if let Some(l) = self.tasks.language() {
                about.push(prompt::language(l));
            }
            self.deliver().await;
            task.with(|i| {
                i.talk.about = note(&about.join(" "));
                i.talk.tell(vec![i.talk.about.clone()]);
                if let Some(u) = start {
                    // Saves the model from having to ask for the page it needs anyway.
                    let input = json!({ "steps": [{ "action": "navigate", "url": u.as_str() }] });
                    let call = Call {
                        id: "start".into(),
                        name: "act".into(),
                        input,
                        broken: None,
                    };
                    i.talk.turns.push(Arc::new(Turn::Answer(Answer {
                        provider: String::new(),
                        model: String::new(),
                        text: String::new(),
                        calls: vec![call],
                        raw: Vec::new(),
                    })));
                }
            });
            return false;
        }
        if let Some(u) = start {
            let go =
                json!({ "session": s.id, "steps": [{ "action": "navigate", "url": u.as_str() }] });
            self.use_tool("act", go).await;
        }
        let when = task.see(|i| i.when.clone());
        let mut said = REOPENED.to_string();
        if !when.is_empty() {
            said = format!("{said} It is {when}.");
        }
        self.notes.push(said);
        task.with(|i| {
            i.line(Own::Reopened);
            // These were meant for the page as it was.
            for c in i.talk.open_calls() {
                i.talk
                    .result(&c, "Not done. The browser had to be opened again.", true);
            }
            i.talk.hand_over();
        });
        false
    }

    async fn no_browser(&mut self, e: &airlock_core::Error) -> bool {
        self.halt(Halt::Browser {
            code: e.code.to_string(),
            message: e.message.clone(),
        })
        .await;
        false
    }

    /// Stops until the user wants to go on.
    async fn halt(&mut self, h: Halt) {
        self.tries = 0;
        self.answers = 0;
        self.task.with(|i| {
            i.phase = Phase::Quiet;
            i.retry = None;
            i.again = false;
            i.line(Own::Stopped { halt: h.clone() });
            i.state(halted(h));
        });
        self.save().await;
        self.task.until(|i| i.again.then_some(())).await;
        self.task.with(|i| {
            i.again = false;
            i.state(State::Working);
        });
    }

    /// Takes the keys of all providers out of a text.
    async fn no_keys(&self, text: String) -> String {
        let clean = self.tasks.vault(move |v| {
            let mut text = text;
            for p in &v.providers()?.list {
                if let Ok(Some(k)) = v.provider_key(p)
                    && k.len() >= 8
                    && text.contains(k.as_str())
                {
                    text = text.replace(k.as_str(), "(an API key, hidden)");
                }
            }
            Ok(text)
        });
        clean
            .await
            .unwrap_or_else(|_| "(Airlock could not check this text for secrets.)".into())
    }

    /// Hands over what Airlock and the user have to say.
    async fn deliver(&mut self) {
        let Some(s) = self.session() else { return };
        let mail = self.task.with(|i| std::mem::take(&mut i.mail));
        let mut texts: Vec<_> = std::mem::take(&mut self.notes)
            .iter()
            .map(|n| note(n))
            .collect();
        if !mail.is_empty() {
            self.answers = 0;
            if self.task.see(|i| i.paused) {
                texts.push(note(
                    "The user has paused you. Answer them, but your steps on the page wait until they let you go on.",
                ));
            }
        }
        for m in mail {
            let m = no_note(&s.user_wrote(&self.no_keys(m).await));
            self.task.with(|i| i.talk.asked.push(m.clone()));
            texts.push(m);
        }
        self.task.with(|i| i.talk.tell(texts));
    }

    /// Does what the last answer asks for. Returns true if the task is finished.
    async fn calls(&mut self) -> bool {
        let task = self.task.clone();
        for c in task.see(|i| i.talk.open_calls()) {
            // Neither needs the page.
            if c.broken.is_none() && c.name == "name_task" {
                task.with(|i| {
                    let text = |k: &str| {
                        c.input[k]
                            .as_str()
                            .unwrap_or_default()
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    let (name, short) = (text("name"), text("short"));
                    if !i.talk.named && !name.is_empty() {
                        i.talk.named = true;
                        i.talk.head.name = clip(&name, 80);
                        i.talk.head.short = clip(if short.is_empty() { &name } else { &short }, 22);
                    }
                    i.talk.result(&c, "Named.", false);
                });
                continue;
            }
            if !self.wait(|i| !i.paused || !i.mail.is_empty()).await {
                return false;
            }
            if !task.see(|i| i.mail.is_empty()) {
                task.with(|i| {
                    i.talk
                        .result(&c, "Not done. The user has written to you first.", true)
                });
                continue;
            }
            if c.broken.is_some() {
                task.with(|i| {
                    i.talk
                        .result(&c, "Not done. The arguments were not valid JSON.", true)
                });
                continue;
            }
            if c.name == "finish" {
                let report = self
                    .no_keys(c.input["report"].as_str().unwrap_or_default().trim().into())
                    .await;
                if let Some(s) = self.session().filter(|_| !report.is_empty()) {
                    s.agent_wrote(&report);
                }
                task.with(|i| {
                    i.talk
                        .result(&c, "The user has read this. The browser is closed.", false);
                    i.talk.mend();
                });
                return true;
            }
            if !self.open().await {
                // The rest was answered there.
                break;
            }
            self.call(&c).await;
        }
        task.with(|i| {
            i.phase = Phase::Quiet;
            i.talk.hand_over();
        });
        if self.saved.elapsed() > SAVE_EVERY {
            self.save().await;
        }
        false
    }

    async fn call(&mut self, c: &Call) {
        let task = self.task.clone();
        let Some(s) = self.session() else { return };
        let files = task.see(|i| i.talk.head.order.files.clone());
        let downloads = self.tasks.engine().config().downloads_dir.clone();
        let mut input = c.input.clone();
        let known = self.tools.iter().any(|t| t.name == c.name);
        let refused = match known {
            true => find_files(&mut input, &files, &downloads).err(),
            false => Some(format!("There is no tool {:?}.", c.name)),
        };
        if let Some(why) = refused {
            task.with(|i| i.talk.result(c, &format!("Not done. {why}"), true));
            return;
        }
        input["session"] = s.id.clone().into();
        task.with(|i| {
            i.phase = Phase::Acting;
            i.talk.running = Some(c.id.clone());
        });
        let (mut text, image, failed) = self.use_tool(&c.name, input).await;
        // Where things are on this computer is nobody's business.
        for (name, path) in attached(&files) {
            text = text.replace(&path.display().to_string(), &name);
        }
        for end in ["\\", "/"] {
            text = text.replace(&format!("{}{end}", downloads.display()), "");
        }
        let text = no_note(&self.no_keys(text).await);
        task.with(|i| {
            i.phase = Phase::Quiet;
            i.collect();
            // If the user had the page during the step, its result says so.
            i.given = false;
            i.talk.place = s.place().or(i.talk.place.take());
            i.talk.result(c, &text, failed);
            if let Some(r) = i.talk.results.last_mut() {
                r.image = image;
            }
            if i.paused {
                s.set_pause(Pause::Hold);
            }
        });
    }

    async fn use_tool(&self, name: &str, input: Value) -> (String, Option<Image>, bool) {
        let toolbox = self.toolbox.as_ref().expect("the browser was opened");
        match toolbox.call(name, input).await {
            Some(o) => {
                let (text, image) = text_of(&o);
                (text, image, o.is_error)
            }
            None => ("There is no such tool.".into(), None, true),
        }
    }

    /// Asks the model, once. What went wrong is tried again from the outside, after
    /// everything else that may have changed.
    async fn ask(&mut self) {
        let task = self.task.clone();
        let choice = task.see(|i| i.talk.head.order.model.clone());
        let (provider, model, endpoint) = match self.tasks.chosen(&choice).await {
            Ok(c) => c,
            Err(t) => return self.trouble(&choice.provider, "The AI", t).await,
        };
        if self.answers >= MOST_ANSWERS {
            return self.halt(Halt::Long).await;
        }
        let most = model.window.map_or(LONG_UNKNOWN, |w| w * 3 / 4).min(LONG);
        let shorten = task.see(|i| i.talk.length) > most;
        let turns = task.with(|i| {
            i.talk.head.model.clone_from(&model.name);
            i.phase = if shorten {
                Phase::Shortening
            } else {
                Phase::Thinking
            };
            i.draft.clear();
            i.talk.turns.clone()
        });
        let asked = |turns| Ask {
            provider: &choice.provider,
            model: &model,
            system: SYSTEM,
            tools: &self.tools,
            turns,
            about: &task.id,
        };
        let client = &self.tasks.client;
        let question;
        let answer = if shorten {
            question = with_question(&turns);
            client.ask(&endpoint, &asked(&question), &mut |_| {}).await
        } else {
            client
                .ask(&endpoint, &asked(&turns), &mut |t| task.write(t))
                .await
        };
        let mut reply = match answer {
            Ok(r) => r,
            Err(t) if t.kind == Kind::TooLong && !self.shortened => {
                // Then even asking for a summary is too long, unless old pages are left out.
                self.shortened = true;
                let question = with_question(&without_pages(&turns));
                task.with(|i| {
                    i.phase = Phase::Shortening;
                    i.draft.clear();
                });
                match client.ask(&endpoint, &asked(&question), &mut |_| {}).await {
                    Ok(r) => {
                        self.pay(&provider, &model.id, r.usage);
                        self.shorten(r);
                    }
                    Err(t) => self.trouble(&provider.id, &provider.name, t).await,
                }
                return;
            }
            Err(t) => return self.trouble(&provider.id, &provider.name, t).await,
        };
        self.tries = 0;
        self.answers += 1;
        self.tasks.provider_did(&provider.id, None);
        self.pay(&provider, &model.id, reply.usage);
        if shorten {
            return self.shorten(reply);
        }
        self.shortened = false;
        // Should it have read one somewhere, it goes no further.
        reply.answer.text = self.no_keys(reply.answer.text).await;
        self.answered(reply);
    }

    fn pay(&mut self, p: &airlock_core::vault::providers::Provider, model: &str, u: Usage) {
        let cost = price::cost(p.wire, &p.url, model, u);
        self.task.with(|i| {
            let h = &mut i.talk.head;
            h.usage.add(u);
            if let Some(c) = cost {
                *h.cost.get_or_insert_default() += c;
            }
        });
        let tokens = u.read() + u.output;
        match &mut self.owed {
            Some((id, usd, all)) if *id == p.id => {
                *usd += cost.unwrap_or(0.0);
                *all += tokens;
            }
            // Another provider's share is written with the next one of the same.
            other => {
                if let Some((id, usd, all)) =
                    other.replace((p.id.clone(), cost.unwrap_or(0.0), tokens))
                {
                    let tasks = self.tasks.clone();
                    tokio::spawn(async move { tasks.spend(id, usd, all).await });
                }
            }
        }
    }

    fn answered(&mut self, r: Reply) {
        let text = r.answer.text.trim();
        if let Some(s) = self.session().filter(|_| !text.is_empty()) {
            s.agent_wrote(text);
        }
        let silent = text.is_empty() && r.answer.calls.is_empty();
        let cut = r.stop == Stop::Length;
        self.empty = if silent { self.empty + 1 } else { 0 };
        if cut && r.answer.calls.is_empty() {
            self.notes.push("Your answer was cut off because it was too long. Go on from there, in smaller parts.".into());
        } else if silent && self.empty <= 2 {
            self.notes.push(
                "Your answer was empty. Go on with the task, or call finish with your report."
                    .into(),
            );
        }
        self.task.with(|i| {
            i.phase = Phase::Quiet;
            i.draft.clear();
            i.collect();
            i.talk.length = r.usage.read() + r.usage.output;
            i.talk.turns.push(Arc::new(Turn::Answer(r.answer)));
            if cut {
                // Even one that looks complete may have been meant to go on.
                for c in i.talk.open_calls() {
                    i.talk.result(&c, "Not done. Your answer was cut off because it was too long. Take smaller steps.", true);
                }
                i.talk.hand_over();
            }
        });
    }

    /// Goes on with a summary in place of the conversation. It stays the model's own words,
    /// since it may repeat what a page said.
    fn shorten(&mut self, r: Reply) {
        let text = no_note(r.answer.text.trim());
        if text.is_empty() {
            // It goes on as long as it can, and is asked again when it has to be.
            self.task.with(|i| i.talk.length = 0);
            return;
        }
        self.shortened = true;
        self.task.with(|i| {
            i.phase = Phase::Quiet;
            i.talk.shorten(text);
            i.line(Own::Shortened);
        });
    }

    async fn trouble(&mut self, id: &str, name: &str, t: Trouble) {
        self.task.with(|i| i.draft.clear());
        let wait = self.tasks.retries.get(self.tries).filter(|_| t.passing);
        let far = t.after.is_some_and(|s| s > 120);
        let wait = wait.filter(|_| !far);
        // Once is nothing to speak of.
        if t.of_provider() && (wait.is_none() || self.tries > 0) {
            self.tasks.provider_did(id, Some(&t));
        }
        let Some(wait) = wait else {
            let halt = Halt::Provider {
                provider: id.into(),
                name: name.into(),
                trouble: t,
            };
            return self.halt(halt).await;
        };
        self.tries += 1;
        // Not all at the same moment, if several tasks were refused together.
        let wait = wait.mul_f64(rand::random_range(0.8..1.2));
        let wait = wait.max(Duration::from_secs(t.after.unwrap_or(0)));
        self.task.with(|i| {
            i.phase = Phase::Thinking;
            i.again = false;
            i.retry = Some(Retry {
                trouble: t,
                at: now_ms() + wait.as_millis() as u64,
            });
        });
        let _ = tokio::time::timeout(wait, self.task.until(|i| i.again.then_some(()))).await;
        self.task.with(|i| {
            i.retry = None;
            i.again = false;
        });
    }

    async fn save(&mut self) {
        self.saved = Instant::now();
        if let Some((id, usd, tokens)) = self.owed.take() {
            self.tasks.spend(id, usd, tokens).await;
        }
        if !self.tasks.keeps() {
            return;
        }
        let talk = self.task.with(|i| {
            i.collect();
            i.talk.clone()
        });
        let saved = self.tasks.vault(move |v| {
            let json = |r: serde_json::Result<Vec<u8>>| r.expect("serialisable");
            v.set_talk(
                &talk.head.id,
                &json(serde_json::to_vec(&talk.head)),
                &json(serde_json::to_vec(&talk)),
            )
        });
        if let Err(e) = saved.await {
            tracing::warn!("a conversation could not be saved: {e}");
        }
    }
}

fn clip(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((i, _)) => format!("{}…", text[..i].trim_end()),
        None => text.into(),
    }
}

/// What stands before every conversation. Models may refuse one whose beginning has changed.
fn frame(tools: &[Tool]) -> u64 {
    let mut h = DefaultHasher::new();
    SYSTEM.hash(&mut h);
    for t in tools {
        (&t.name, &t.description, t.schema.to_string()).hash(&mut h);
    }
    h.finish()
}

/// Files of the user by the names that the model knows.
fn attached(files: &[std::path::PathBuf]) -> impl Iterator<Item = (String, &Path)> {
    let name = |p: &Path| {
        p.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    };
    files.iter().enumerate().map(move |(i, p)| {
        let twin = files[..i].iter().any(|o| name(o) == name(p));
        let n = if twin {
            format!("{} {}", i + 1, name(p))
        } else {
            name(p)
        };
        (n, p.as_path())
    })
}

/// Puts the paths in for names of files. An agent may only offer what the user has attached
/// or what it has downloaded, whatever else is on this computer.
fn find_files(
    input: &mut Value,
    files: &[std::path::PathBuf],
    downloads: &Path,
) -> Result<(), String> {
    let steps = input
        .get_mut("steps")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten();
    for f in steps
        .filter_map(|s| s.get_mut("files")?.as_array_mut())
        .flatten()
    {
        let name = f.as_str().unwrap_or_default();
        let bare = !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "..";
        let down = downloads.join(name);
        let path = attached(files)
            .find(|(n, _)| n == name)
            .map(|(_, p)| p.to_path_buf());
        let path = path.or_else(|| (bare && down.is_file()).then_some(down));
        let Some(path) = path else {
            let known: Vec<_> = attached(files).map(|(n, _)| format!("{n:?}")).collect();
            return Err(format!(
                "There is no file {name:?} for you. You can upload files that the user attached ({}) and files that you downloaded, by name.",
                if known.is_empty() {
                    "none".into()
                } else {
                    known.join(", ")
                }
            ));
        };
        *f = path.display().to_string().into();
    }
    Ok(())
}

/// The conversation with the request for a summary at its end.
fn with_question(turns: &[Arc<Turn>]) -> Vec<Arc<Turn>> {
    let mut turns = turns.to_vec();
    let mut last = match turns.pop().map(|t| (*t).clone()) {
        Some(Turn::Told(t)) => t,
        Some(t) => {
            turns.push(Arc::new(t));
            Told::default()
        }
        None => Told::default(),
    };
    last.texts.push(note(SUMMARIZE));
    turns.push(Arc::new(Turn::Told(last)));
    turns
}

/// The conversation with only the beginnings of what the tools gave back.
fn without_pages(turns: &[Arc<Turn>]) -> Vec<Arc<Turn>> {
    let short = |t: &Arc<Turn>| {
        let mut t = (**t).clone();
        match &mut t {
            Turn::Told(t) => {
                for r in &mut t.results {
                    r.image = None;
                    r.text = clip(&r.text, 600);
                }
            }
            // What a model has thought does not fit to a conversation that has changed.
            Turn::Answer(a) => a.raw.clear(),
        }
        Arc::new(t)
    };
    turns.iter().map(short).collect()
}

impl Talk {
    /// Whether the user has written something that the model has not answered.
    fn unread_words(&self) -> bool {
        matches!(self.turns.last().map(|t| &**t), Some(Turn::Told(t)) if !t.texts.is_empty())
    }

    /// Notes what stands before the conversation. If that is new, what the models thought
    /// does not fit any more and is left out.
    fn fits(&mut self, frame: u64) {
        if self.frame.replace(frame).is_some_and(|f| f != frame) {
            for t in &mut self.turns {
                if let Turn::Answer(a) = Arc::make_mut(t) {
                    a.raw.clear();
                }
            }
        }
    }

    fn shorten(&mut self, summary: String) {
        let mut texts = vec![
            self.about.clone(),
            note(
                "The conversation until here was summarized. These are all messages of the user in it, in their order.",
            ),
        ];
        texts.extend(self.asked.iter().cloned());
        let summary = Answer {
            provider: String::new(),
            model: String::new(),
            text: format!("My summary of what happened so far:\n\n{summary}"),
            calls: Vec::new(),
            raw: Vec::new(),
        };
        let on =
            "Go on with the task from there. Look at the page first: refs from before may be gone.";
        self.length = 0;
        self.turns = vec![
            Arc::new(Turn::Told(Told {
                results: vec![],
                texts,
            })),
            Arc::new(Turn::Answer(summary)),
            Arc::new(Turn::Told(Told {
                results: vec![],
                texts: vec![note(on)],
            })),
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn only_attached_and_downloaded_files_can_be_uploaded() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        for f in ["secret.txt", "downloads/invoice.pdf"] {
            std::fs::write(dir.path().join(f), "x").unwrap();
        }
        let files = [PathBuf::from("/a/list.csv"), PathBuf::from("/b/list.csv")];
        let find = |name: &str| {
            let mut v = json!({ "steps": [{ "action": "click" }, { "action": "upload", "files": [name] }] });
            find_files(&mut v, &files, &downloads)
                .map(|()| v["steps"][1]["files"][0].as_str().unwrap().to_string())
        };
        assert_eq!(find("list.csv").unwrap(), "/a/list.csv");
        assert_eq!(find("2 list.csv").unwrap(), "/b/list.csv");
        assert!(find("invoice.pdf").unwrap().ends_with("invoice.pdf"));
        let whole = dir.path().join("secret.txt").display().to_string();
        for bad in [
            "../secret.txt",
            "..\\secret.txt",
            &whole,
            "",
            "..",
            "other.pdf",
            "/a/list.csv",
        ] {
            let e = find(bad).unwrap_err();
            assert!(e.contains("\"2 list.csv\""), "{e}");
        }
    }
}
