//! Finding things by what they are called: an element to click that has no ref yet, and an
//! option in a list that the page builds itself.
//!
//! Either exactly one thing has the name, or the step fails and says which ones there are.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::action::{ACTION_CAP, Step, page_error};
use crate::error::{Code, Error, Result};
use crate::session::{FrameRef, Session};
use crate::snapshot::clip;
use crate::timing::timed;

/// How long something may take to appear after the page has settled.
const LATE: Duration = Duration::from_secs(2);
/// How long a list is looked through that shows or loads only a part at a time.
const LOOK: Duration = Duration::from_secs(10);

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

/// The one that is meant, of all that have the name. Those that are disabled count only
/// when there is no other. `None` when there is none at all.
fn one(hits: &[Value], nth: Option<usize>, r: &str) -> Result<Option<Value>> {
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
        (n, _) => {
            let v = json!({ "err": "AMBIGUOUS", "matches": all, "count": n, "nth": nth });
            Err(page_error(&v, r).expect("an error"))
        }
    }
}

impl Session {
    /// The ref of the element that a step names.
    pub(crate) async fn find_named(
        &self,
        tab: u32,
        name: &str,
        nth: Option<usize>,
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
            if late || hits.iter().any(|h| h["disabled"] != true) {
                if let Some(hit) = one(&hits, nth, "")? {
                    return Ok(text(&hit, "ref"));
                }
                self.hide_secret_names(&mut close).await;
                let v = json!({ "err": "ELEMENT_NOT_FOUND", "matches": close });
                return Err(page_error(&v, "").expect("an error"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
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
        let target = s.target.as_deref().unwrap_or_default();
        if wanted.iter().any(|w| w.trim().is_empty()) {
            return Err(Error::bad("select needs the text of an option"));
        }
        let click = Step {
            action: "click".into(),
            target: s.target.clone(),
            ..Default::default()
        };
        for again in [false, true] {
            let r = &self.resolve_ref(tab, target).await?;
            let p = self
                .on_element(tab, s, r, &format!("picker({})", r.n))
                .await?;
            if p["open"] == true {
                break;
            }
            self.click(tab, &click, r).await?;
            self.after_action(tab, Some(&r.frame)).await;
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
        for w in wanted {
            // It may have led to another page, where numbers mean other elements.
            let r = &self.resolve_ref(tab, target).await?;
            let many = self.look_through(tab, s, r).await?;
            if wanted.len() > 1 && !many {
                return Err(Error::new(
                    Code::InvalidValue,
                    format!("{target} does not say that it takes more than one option"),
                )
                .hint("give one value, or choose the others in steps of their own"));
            }
            self.take_option(tab, s, r, w, many).await?;
        }
        Ok(())
    }

    async fn read_options(&self, tab: u32, s: &Step, r: &FrameRef, fresh: bool) -> Result<Value> {
        self.on_element(tab, s, r, &format!("readOptions({}, {fresh})", r.n))
            .await
    }

    /// Scrolls the open list and waits for what that brings. `quick` is for lists that draw
    /// their options anew, which takes a frame.
    async fn roll(&self, tab: u32, r: &FrameRef, to: Value, quick: bool) -> Result<bool> {
        self.watch(tab, false);
        let call = format!("rollOptions({}, {to})", r.n);
        let moved = self.page_call(tab, &r.frame, &call).await?["moved"] == true;
        if moved && quick {
            self.settle_briefly(tab, Some(&r.frame), ACTION_CAP).await;
        } else if moved {
            self.settle(tab, Some(&r.frame), ACTION_CAP).await;
        }
        Ok(moved)
    }

    /// Reads all options of the open list, also those that it only shows or loads once it is
    /// scrolled: another one of the same name may be among them. Tells whether the list takes
    /// more than one.
    async fn look_through(&self, tab: u32, s: &Step, r: &FrameRef) -> Result<bool> {
        let start = Instant::now();
        let mut v = loop {
            let v = self.read_options(tab, s, r, true).await?;
            if v["ready"] == true || start.elapsed() > LATE {
                break v;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        if v["count"] == 0 {
            let e = Error::new(
                Code::NotASelect,
                "no list of options appeared that Airlock can tell",
            );
            return Err(e.hint("look at the page: if there is something to choose from, click it by ref or name. Some lists need text in a search field first"));
        }
        let many = v["many"] == true;
        if v["rolls"] != true {
            return Ok(many);
        }
        let start = Instant::now();
        // It may be open at the chosen option, or where an earlier step has left it.
        if self.roll(tab, r, json!("top"), false).await? {
            v = self.read_options(tab, s, r, true).await?;
        }
        // Mostly all of it is there, and one look at the end proves it.
        while v["kept"] == true {
            if !self.roll(tab, r, json!("bottom"), false).await? {
                return Ok(many);
            }
            v = self.read_options(tab, s, r, false).await?;
            if v["added"] == 0 && v["kept"] == true {
                return Ok(many);
            }
            if start.elapsed() > LOOK {
                self.too_long();
                return Ok(many);
            }
        }
        // What is out of view is not there: from the top, page by page.
        self.roll(tab, r, json!("top"), false).await?;
        self.read_options(tab, s, r, true).await?;
        loop {
            let moved = self.roll(tab, r, json!("on"), true).await?;
            if !moved {
                // More of it may still be coming.
                self.settle(tab, Some(&r.frame), ACTION_CAP).await;
            }
            let v = self.read_options(tab, s, r, false).await?;
            if !moved && v["added"] == 0 {
                return Ok(many);
            }
            if start.elapsed() > LOOK {
                self.too_long();
                return Ok(many);
            }
        }
    }

    fn too_long(&self) {
        self.notice("the list is too long to look through, so there may be more options of the same name further down; a search field in it helps");
    }

    async fn take_option(
        self: &Arc<Self>,
        tab: u32,
        s: &Step,
        r: &FrameRef,
        want: &str,
        many: bool,
    ) -> Result<()> {
        let target = s.target.as_deref().unwrap_or_default();
        let call = format!("optionsCalled({}, {})", r.n, json!(want));
        let mut v = self.on_element(tab, s, r, &call).await?;
        let mut hits = match v["hits"].take() {
            Value::Array(a) => a,
            _ => Vec::new(),
        };
        self.hide_secret_names(&mut hits).await;
        let Some(hit) = one(&hits, s.nth, target)? else {
            v["err"] = "OPTION_NOT_FOUND".into();
            // Before cutting, or a part of a secret would be left.
            for o in v["options"].as_array_mut().into_iter().flatten() {
                *o = clip(&self.scrub(o.as_str().unwrap_or_default().into()), 60).into();
            }
            return Err(page_error(&v, target).expect("an error"));
        };
        if hit["disabled"] == true {
            let v = json!({ "err": "OPTION_DISABLED" });
            return Err(page_error(&v, target).expect("an error"));
        }
        let i = &hit["i"];
        let find = format!("optionAt({}, {i})", r.n);
        let mut at = self.on_element(tab, s, r, &find).await?;
        if at["ref"].is_null() {
            self.roll(tab, r, at["top"].clone(), false).await?;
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
            return Ok(());
        }
        let click = Step {
            action: "click".into(),
            target: Some(option.into()),
            ..Default::default()
        };
        let o = self.resolve_ref(tab, option).await?;
        self.click(tab, &click, &o).await?;
        self.after_action(tab, Some(&r.frame)).await;

        // A page that has moved on, or drawn its control anew, cannot be asked.
        let Ok(r) = self.resolve_ref(tab, target).await else {
            return Ok(());
        };
        let v = self
            .page_call(tab, &r.frame, &format!("tookOption({}, {i})", r.n))
            .await?;
        if v["command"] == true || v["shows"] == true || many && v["on"] == true {
            return Ok(());
        }
        if v["gone"] == true || v["changed"] == true || v["on"] == true {
            self.notice(format!(
                "the option was clicked, but {target} does not show its name; check that it was taken"
            ));
            return Ok(());
        }
        Err(Error::new(
            Code::InvalidValue,
            format!("the option was clicked, but {target} did not change"),
        )
        .hint("look at the page to see whether it was taken before you repeat the step"))
    }
}
