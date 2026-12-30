//! Finding things by what they are called: an element to click that has no ref yet, and an
//! option in a list that the page builds itself.
//!
//! Either exactly one thing has the name, or the step fails and says which ones there are.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::action::{ACTION_CAP, Step};
use crate::error::{Code, Error, Result};
use crate::session::{FrameRef, Session};
use crate::snapshot::clip;
use crate::timing::timed;

/// How long something may take to appear after the page has settled.
const LATE: Duration = Duration::from_secs(2);
/// How long a list is looked through that shows or loads only a part at a time. A slow computer
/// takes about 15 s for 300 options of which it draws eight.
const LOOK: Duration = Duration::from_secs(20);
/// How long a disabled option at the end of a list may be a sign that more is coming.
const TAIL: Duration = Duration::from_millis(600);
/// How long after a move a page may wait before it asks for more.
const PAUSE: Duration = Duration::from_millis(300);
/// How long another element may take to appear when the one of that name was there before.
const OTHER: Duration = Duration::from_millis(700);

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

/// The one that is meant, of all that have the name, or what the page would say is wrong.
/// Those that are disabled count only when there is no other. `None` when there is none at all.
fn one(hits: &[Value], nth: Option<usize>) -> std::result::Result<Option<Value>, Value> {
    let usable: Vec<_> = hits.iter().filter(|h| h["disabled"] != true).collect();
    let all = if usable.is_empty() {
        hits.iter().collect()
    } else {
        usable
    };
    match (all.len(), nth) {
        (0, _) => Ok(None),
        (1, None) => Ok(Some(all[0].clone())),
        (n, Some(i)) if i <= n => Ok(Some(all[i - 1].clone())),
        // None of them would do.
        _ if all[0]["disabled"] == true && nth.is_none() => Ok(Some(all[0].clone())),
        (n, _) => Err(json!({ "err": "AMBIGUOUS", "matches": all, "count": n, "nth": nth })),
    }
}

/// What is left open can cover what the next step is about.
fn still_open(e: Error) -> Error {
    let hint = e.hint.clone().map_or(String::new(), |h| h + ". ");
    e.hint(format!(
        "{hint}The list is still open: go on with it, or press Escape before you turn to something else"
    ))
}

impl Session {
    /// The refs that elements have now which later steps of a call name.
    pub(crate) async fn named_already(&self, names: &[&str]) -> HashSet<String> {
        let tab = self.state.lock().in_use();
        let Ok(tab) = self.usable_tab(tab) else {
            return HashSet::new();
        };
        let call = format!("namedAny({})", json!(names));
        let all = self.in_shown_frames(tab, &call).await.unwrap_or_default();
        let refs = all.iter().filter_map(Value::as_array).flatten();
        refs.filter_map(Value::as_str).map(Into::into).collect()
    }

    /// The ref of the element that a step names. One of `already` may not be the one that is
    /// meant, if an earlier step was to bring that.
    pub(crate) async fn find_named(
        &self,
        tab: u32,
        name: &str,
        nth: Option<usize>,
        already: &HashSet<String>,
    ) -> Result<String> {
        let _t = timed("find by name");
        if name.trim().is_empty() {
            return Err(Error::bad("name is empty"));
        }
        let call = format!("named({})", json!(name));
        let start = Instant::now();
        loop {
            let (mut hits, mut close) = (Vec::new(), Vec::new());
            for mut v in self.in_shown_frames(tab, &call).await? {
                for (key, all) in [("hits", &mut hits), ("close", &mut close)] {
                    if let Value::Array(a) = v[key].take() {
                        all.extend(a);
                    }
                }
            }
            self.hide_secret_names(&mut hits).await;
            let late = start.elapsed() > LATE;
            let usable = hits.iter().filter(|h| h["disabled"] != true);
            let usable: Vec<_> = usable.map(|h| already.contains(&text(h, "ref"))).collect();
            let enough = usable.len() >= nth.unwrap_or(1).max(1);
            let old = usable == [true];
            if late || enough && (!old || start.elapsed() > OTHER) {
                let found = match one(&hits, nth) {
                    Ok(found) => found,
                    Err(v) => return Err(self.said_wrong(v, "").await),
                };
                if let Some(hit) = found {
                    if old {
                        self.notice("what was clicked by name was already there before the earlier steps; if one of them was to bring another, check what happened");
                    }
                    return Ok(text(&hit, "ref"));
                }
                self.hide_secret_names(&mut close).await;
                let v = json!({ "err": "ELEMENT_NOT_FOUND", "matches": close });
                return Err(self.said_wrong(v, "").await);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn said_wrong(&self, v: Value, r: &str) -> Error {
        let e = self.page_error(v, r).await;
        e.unwrap_or_else(|| Error::new(Code::Internal, "no reason given"))
    }

    /// Ends one click of a step that makes several. Each is a thing of its own for the user to
    /// agree to: what they allowed for one must not cover the next. `answers` is how many they
    /// had given before it.
    async fn click_done(&self, tab: u32, frame: Option<&str>, answers: u64) -> Result<()> {
        let stopped = {
            let st = self.state.lock();
            st.held().is_some() || st.consent.answers != answers
        };
        if stopped {
            self.answers_in().await.map_err(|e| match e.code {
                Code::AwaitingUser => {
                    e.hint("nothing was chosen yet; once the user has answered, repeat the step")
                }
                _ => e,
            })?;
            self.after_action(tab, frame).await;
        }
        let c = &mut self.state.lock().consent;
        if let Some(e) = c.refused.take() {
            return Err(e);
        }
        c.begin(true);
        Ok(())
    }

    /// Whoever could find what is hidden from them by its name could guess it letter by letter.
    async fn hide_secret_names(&self, all: &mut Vec<Value>) {
        if self.account.get().is_none() || all.is_empty() {
            return;
        }
        self.refresh_secrets().await;
        all.retain(|h| {
            let name = text(h, "name");
            self.scrub(name.clone()) == name
        });
        for h in all {
            h["near"] = self.scrub(text(h, "near")).into();
        }
    }

    /// Chooses from a list that the page builds itself, the way a person does: opens it,
    /// finds the option and clicks it.
    pub(crate) async fn choose(
        self: &Arc<Self>,
        tab: u32,
        s: &Step,
        wanted: &[String],
    ) -> Result<()> {
        let _t = timed("choose");
        if wanted.iter().any(|w| w.trim().is_empty()) {
            return Err(Error::bad("select needs the text of an option"));
        }
        // For all of it, since a client gives up after a minute.
        let left = self.state.lock().consent.patience();
        let until = Instant::now() + LOOK.min(left / 2);
        let mut shown: Vec<&str> = Vec::new();
        for (i, w) in wanted.iter().enumerate() {
            let answers = self.state.lock().consent.answers;
            let mut taken = self
                .choose_one(tab, s, w, wanted.len() > 1, until, &mut shown)
                .await;
            if taken.is_ok() && i + 1 < wanted.len() {
                taken = self.click_done(tab, None, answers).await;
            }
            if let Err(e) = taken {
                return Err(match i {
                    0 => e,
                    _ => Error {
                        message: format!("{} (the first {i} of the values were taken)", e.message),
                        ..e
                    },
                });
            }
        }
        Ok(())
    }

    /// `shown` are the options chosen before that the control has shown.
    async fn choose_one<'a>(
        self: &Arc<Self>,
        tab: u32,
        s: &Step,
        want: &'a str,
        several: bool,
        until: Instant,
        shown: &mut Vec<&'a str>,
    ) -> Result<()> {
        let target = s.target.as_deref().unwrap_or_default();
        let since = self.open_list(tab, s).await?;
        // It may have led to another page, where numbers mean other elements.
        let r = &self.resolve_ref(tab, target).await?;
        let many = self.look_through(tab, s, r, since, until).await?;
        if several && !many {
            let e = Error::new(
                Code::InvalidValue,
                format!("{target} does not say that it takes more than one option"),
            );
            return Err(still_open(e.hint("give one value")));
        }
        let shows = self.take_option(tab, s, r, want, many).await?;
        if !shown.is_empty() {
            let call = format!("missing({}, {})", r.n, json!(shown));
            let v = self.on_element(tab, s, r, &call).await?;
            if v["missing"].as_array().is_some_and(|m| !m.is_empty()) {
                return Err(Error::new(
                    Code::InvalidValue,
                    format!("{target} no longer shows an option that was chosen before"),
                )
                .hint("look at the page to see what is chosen now"));
            }
        }
        if shows {
            shown.push(want);
        }
        Ok(())
    }

    /// Opens the list of a control unless it is open. Returns when that began.
    async fn open_list(self: &Arc<Self>, tab: u32, s: &Step) -> Result<Instant> {
        let target = s.target.as_deref().unwrap_or_default();
        let click = Step {
            action: "click".into(),
            target: s.target.clone(),
            ..Default::default()
        };
        let since = Instant::now();
        for again in [false, true] {
            let r = &self.resolve_ref(tab, target).await?;
            let p = self
                .on_element(tab, s, r, &format!("picker({})", r.n))
                .await?;
            if p["open"] == true {
                break;
            }
            let answers = self.state.lock().consent.answers;
            self.click(tab, &click, r).await?;
            self.after_action(tab, Some(&r.frame)).await;
            self.click_done(tab, Some(&r.frame), answers).await?;
            // It says that it was open, without a sign of which list is its own. Then the
            // click has closed that, and another one shows it.
            if again || p["expanded"] != true {
                break;
            }
            let r = &self.resolve_ref(tab, target).await?;
            if self.read_options(tab, s, r, true).await?["count"] != 0 {
                break;
            }
        }
        Ok(since)
    }

    async fn read_options(&self, tab: u32, s: &Step, r: &FrameRef, fresh: bool) -> Result<Value> {
        self.on_element(tab, s, r, &format!("readOptions({}, {fresh})", r.n))
            .await
    }

    /// Scrolls the open list and waits for what that brings. `quick` is for lists that draw
    /// their options anew, which takes a frame.
    async fn roll(
        &self,
        tab: u32,
        r: &FrameRef,
        to: Value,
        quick: bool,
        until: Instant,
    ) -> Result<bool> {
        let left = until.saturating_duration_since(Instant::now());
        let cap = left.clamp(PAUSE, ACTION_CAP);
        self.watch(tab, false);
        let call = format!("rollOptions({}, {to})", r.n);
        let moved = self.page_call(tab, &r.frame, &call).await?["moved"] == true;
        if moved && quick {
            self.settle_briefly(tab, Some(&r.frame), cap).await;
        } else if moved {
            self.settle(tab, Some(&r.frame), cap).await;
        }
        Ok(moved)
    }

    /// Reads the options once nothing more is on its way that the page asked for after `since`.
    async fn read_calm(
        &self,
        tab: u32,
        s: &Step,
        r: &FrameRef,
        fresh: bool,
        since: Instant,
        until: Instant,
    ) -> Result<Value> {
        let start = Instant::now();
        let (mut added, mut kept) = (0, true);
        loop {
            let fetching = self.state.lock().net.fetching(tab, since);
            let mut v = self.read_options(tab, s, r, fresh).await?;
            added += v["added"].as_u64().unwrap_or_default();
            kept &= v["kept"] == true;
            let coming = if v["ready"] != true {
                start.elapsed() < LATE || fetching
            } else {
                fetching || v["tail"] == true && start.elapsed() < TAIL
            };
            if !coming || Instant::now() > until {
                (v["added"], v["kept"]) = (added.into(), kept.into());
                return Ok(v);
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    /// Reads all options of the open list, also those that it only shows or loads once it is
    /// scrolled: another one of the same name may be among them. Tells whether the list takes
    /// more than one.
    async fn look_through(
        &self,
        tab: u32,
        s: &Step,
        r: &FrameRef,
        since: Instant,
        until: Instant,
    ) -> Result<bool> {
        let mut v = self.read_calm(tab, s, r, true, since, until).await?;
        if v["count"] == 0 {
            let e = Error::new(
                Code::NotASelect,
                "no list of options appeared that Airlock can tell",
            );
            return Err(e.hint("look at the page: if there is something to choose from, click it by ref or name. Some lists need text in a search field first"));
        }
        let many = v["many"] == true;
        if v["rolls"] != true || v["whole"] == true {
            return Ok(many);
        }
        // It may be open at the chosen option, or where an earlier step has left it.
        if self.roll(tab, r, json!("top"), false, until).await? {
            v = self.read_options(tab, s, r, true).await?;
        }
        // Mostly all of it is there, and one look at the end proves it.
        while v["kept"] == true {
            let rolled = Instant::now();
            self.roll(tab, r, json!("bottom"), false, until).await?;
            v = self.read_calm(tab, s, r, false, since, until).await?;
            if v["added"] == 0 && v["kept"] == true {
                // Many pages wait a little after a move before they ask for more.
                tokio::time::sleep(PAUSE.saturating_sub(rolled.elapsed())).await;
                self.roll(tab, r, json!("bottom"), true, until).await?;
                v = self.read_calm(tab, s, r, false, since, until).await?;
                if v["added"] == 0 && v["kept"] == true {
                    if Instant::now() < until {
                        let call = format!("readWhole({})", r.n);
                        self.page_call(tab, &r.frame, &call).await?;
                    }
                    return Ok(many);
                }
            }
            if Instant::now() > until {
                self.too_long();
                return Ok(many);
            }
        }
        // What is out of view is not there: from the top, page by page.
        self.roll(tab, r, json!("top"), false, until).await?;
        self.read_calm(tab, s, r, true, since, until).await?;
        let mut rolled = Instant::now();
        loop {
            let mut moved = self.roll(tab, r, json!("on"), true, until).await?;
            let mut v = self.read_options(tab, s, r, false).await?;
            if !moved {
                // More of it may still be coming.
                tokio::time::sleep(PAUSE.saturating_sub(rolled.elapsed())).await;
                v = self.read_calm(tab, s, r, false, since, until).await?;
                moved = self.roll(tab, r, json!("on"), true, until).await?;
            }
            if !moved && v["added"] == 0 {
                return Ok(many);
            }
            if moved {
                rolled = Instant::now();
            }
            if Instant::now() > until {
                self.too_long();
                return Ok(many);
            }
        }
    }

    fn too_long(&self) {
        self.notice("the list is too long to look through, so there may be more options of the same name further down; a search field in it helps");
    }

    /// Returns whether the control shows the option now.
    async fn take_option(
        self: &Arc<Self>,
        tab: u32,
        s: &Step,
        r: &FrameRef,
        want: &str,
        many: bool,
    ) -> Result<bool> {
        let target = s.target.as_deref().unwrap_or_default();
        let call = format!("optionsCalled({}, {})", r.n, json!(want));
        let mut v = self.on_element(tab, s, r, &call).await?;
        let mut hits = match v["hits"].take() {
            Value::Array(a) => a,
            _ => Vec::new(),
        };
        self.hide_secret_names(&mut hits).await;
        let found = match one(&hits, s.nth) {
            Ok(found) => found,
            Err(v) => return Err(still_open(self.said_wrong(v, target).await)),
        };
        let Some(hit) = found else {
            v["err"] = "OPTION_NOT_FOUND".into();
            // Before cutting, or a part of a secret would be left.
            self.refresh_secrets().await;
            for o in v["options"].as_array_mut().into_iter().flatten() {
                *o = clip(&self.scrub(o.as_str().unwrap_or_default().into()), 60).into();
            }
            return Err(still_open(self.said_wrong(v, target).await));
        };
        if hit["disabled"] == true {
            let v = json!({ "err": "OPTION_DISABLED" });
            return Err(still_open(self.said_wrong(v, target).await));
        }
        let i = &hit["i"];
        let find = format!("optionAt({}, {i})", r.n);
        let mut at = self.on_element(tab, s, r, &find).await?;
        if at["ref"].is_null() {
            let soon = Instant::now() + ACTION_CAP;
            self.roll(tab, r, at["top"].clone(), false, soon).await?;
            self.read_options(tab, s, r, false).await?;
            at = self.on_element(tab, s, r, &find).await?;
        }
        let Some(option) = at["ref"].as_str() else {
            return Err(Error::new(
                Code::StaleRef,
                "the list changed while the option was being looked for",
            )
            .hint("look at the page again and repeat the step"));
        };
        if many && at["on"] == true {
            // Another click would take it back.
            return Ok(false);
        }
        let click = Step {
            action: "click".into(),
            target: Some(option.into()),
            ..Default::default()
        };
        let o = self.resolve_ref(tab, option).await?;
        self.click(tab, &click, &o).await?;
        self.after_action(tab, Some(&r.frame)).await;

        // A page that has moved on cannot be asked.
        let Ok(r) = self.resolve_ref(tab, target).await else {
            return Ok(false);
        };
        let v = self
            .page_call(tab, &r.frame, &format!("tookOption({}, {i})", r.n))
            .await?;
        if v["silent"] == true || v["shows"] == true || many && v["on"] == true {
            return Ok(v["shows"] == true);
        }
        if v["gone"] == true || v["changed"] == true || v["on"] == true {
            self.notice(format!(
                "the option was clicked, but {target} does not show its name; check that it was taken"
            ));
            return Ok(false);
        }
        Err(Error::new(
            Code::InvalidValue,
            format!("the option was clicked, but {target} did not change"),
        )
        .hint("look at the page to see whether it was taken before you repeat the step"))
    }
}
