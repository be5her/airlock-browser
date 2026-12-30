//! What an agent can do to a page, and what it is told afterwards.

use std::collections::HashSet;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::approvals::{FileInfo, Outcome, PageSays, Picture, Question};
use crate::egress::Denial;
use crate::error::{Code, Error, Result};
use crate::guard::{self, Kind};
use crate::keys::Chord;
use crate::network::select;
use crate::redact;
use crate::secrets::each_text;
use crate::session::{DialogAnswer, FrameRef, Session, no_tab};
use crate::snapshot::{DEFAULT_MAX_CHARS, clip};
use crate::timing::timed;

pub(crate) const ACTION_CAP: Duration = Duration::from_secs(5);
const NAV_CAP: Duration = Duration::from_secs(20);
const MAX_STEPS: usize = 25;
const MAX_WAIT: Duration = Duration::from_secs(30);

/// One step of `act`. Which fields matter depends on `action`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub action: String,
    #[serde(rename = "ref")]
    pub target: Option<String>,
    /// `click`: what the element is called, instead of its ref.
    pub name: Option<String>,
    /// Which one, counted from 1, when several have the name or the option's text.
    pub nth: Option<usize>,
    pub text: Option<String>,
    pub url: Option<String>,
    pub key: Option<String>,
    pub values: Option<Vec<String>>,
    pub direction: Option<String>,
    pub pages: Option<f64>,
    pub tab: Option<String>,
    pub ms: Option<u64>,
    #[serde(default)]
    pub submit: bool,
    #[serde(default)]
    pub append: bool,
    #[serde(default)]
    pub double: bool,
    pub checked: Option<bool>,
    pub dialog: Option<DialogChoice>,
    /// `type`: real key presses, for fields that react to keys only.
    #[serde(default)]
    pub slowly: bool,
    /// Save files this step makes the page offer.
    #[serde(default)]
    pub download: bool,
    /// `navigate`: open a new tab instead of reusing the active one.
    #[serde(default)]
    pub new_tab: bool,
    /// `wait`: until `text` is no longer on the page.
    #[serde(default)]
    pub gone: bool,
    /// `upload`: absolute paths.
    #[serde(default)]
    pub files: Vec<PathBuf>,
    /// `navigate`, `reload`: load images, media and fonts from now on.
    pub visual: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum DialogChoice {
    Accept,
    Dismiss,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ObserveMode {
    #[default]
    Page,
    Diff,
    Network,
    Screenshot,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObserveOptions {
    /// Instead of the active one, which stays the active one.
    pub tab: Option<String>,
    #[serde(default)]
    pub mode: ObserveMode,
    pub find: Option<String>,
    /// Show one element in full instead of the page.
    #[serde(default, rename = "ref")]
    pub target: Option<String>,
    #[serde(default)]
    pub offset: usize,
    pub max_chars: Option<usize>,
    /// For `network`: the response to read, and a dotted path into it.
    pub id: Option<u32>,
    pub path: Option<String>,
}

#[derive(Debug)]
pub enum Observation {
    Text(String),
    Image { data: String, mime: &'static str },
}

pub struct ActOutcome {
    pub text: String,
    pub error: Option<Error>,
}

/// Wraps page-controlled text so it cannot pass for instructions from the user
/// or from us. The nonce keeps a page from closing the block early.
pub(crate) fn untrusted(body: &str) -> String {
    let nonce: u32 = rand::random();
    format!("<page untrusted=\"true\" id=\"{nonce:08x}\">\n{body}</page id=\"{nonce:08x}\">\n")
}

fn page_error(v: &Value, r: &str) -> Option<Error> {
    let code = Code::from_page(v["err"].as_str()?);
    // Role and code are ours; names, labels and options are the page's.
    let role = v["facts"]["role"].as_str().unwrap_or("element");
    let what = format!("{r} ({role})");
    let mut detail = String::new();
    if let Some(name) = v["facts"]["name"].as_str().filter(|n| !n.is_empty()) {
        let _ = write!(detail, "{r} is named {:?}. ", clip(name, 60));
    }
    if let Some(by) = v["by"].as_str() {
        let _ = write!(detail, "It is covered by: {by}. ");
    }
    if v["options"].is_array() {
        let _ = write!(
            detail,
            "Its options are: {}",
            clip(&v["options"].to_string(), 4000)
        );
    }
    let matches = v["matches"].as_array().map_or(&[][..], Vec::as_slice);
    let matches = &matches[..matches.len().min(50)];
    if !matches.is_empty() {
        detail.push_str(match code {
            Code::Ambiguous => "The ones of that name are: ",
            _ => "Similar ones are: ",
        });
    }
    for (i, m) in matches.iter().enumerate() {
        let s = |k: &str| m[k].as_str().unwrap_or_default();
        let _ = write!(
            detail,
            "{}. {} {:?}",
            i + 1,
            s("role"),
            clip(s("name"), 100)
        );
        if !s("ref").is_empty() {
            let _ = write!(detail, " ref {}", s("ref"));
        }
        if !s("near").is_empty() {
            let _ = write!(detail, " ({})", clip(s("near"), 120));
        }
        detail.push_str("; ");
    }
    let count = v["count"].as_u64().unwrap_or_default();
    let e = match code {
        Code::Ambiguous if !v["nth"].is_null() => Error::new(
            code,
            format!("nth is {}, but only {count} have that name", v["nth"]),
        ),
        Code::Ambiguous => Error::new(code, format!("{count} have that name"))
            .hint("say which one with nth, counted from 1 in the order listed, or use a ref"),
        Code::ElementNotFound => {
            Error::new(code, "nothing that can be clicked has exactly that name").hint(
                "names are the texts in quotes after a role in the page content; or use a ref",
            )
        }
        Code::NotASelect => Error::new(
            code,
            format!("{what} does not open a list that Airlock can tell"),
        )
        .hint("click it, and then the option, by ref or name"),
        Code::ElementDisabled if v["err"] == "OPTION_DISABLED" => {
            Error::new(code, format!("that option in {r} is disabled"))
        }
        Code::StaleRef => Error::new(code, format!("{r} is no longer on the page"))
            .hint("use refs from the latest page content"),
        Code::ElementDisabled => Error::new(code, format!("{what} is disabled"))
            .hint("something else on the page probably has to be filled in first"),
        Code::ElementObscured => Error::new(code, format!("{what} is covered by another element"))
            .hint("dismiss or close the covering element first"),
        Code::ElementNotVisible => Error::new(code, format!("{what} is not visible")),
        Code::OptionNotFound => Error::new(code, format!("no such option in {r}")),
        Code::InvalidValue => Error::new(code, format!("{what} rejected the value")).hint(
            "date inputs take YYYY-MM-DD, time HH:MM, month YYYY-MM, week YYYY-Www, color #rrggbb",
        ),
        _ => Error::new(code, format!("{what}: {code}")),
    };
    Some(e.from_page(detail))
}

/// Only web pages: never `file:`, `chrome:`, `data:` or `javascript:`.
pub fn parse_web_url(raw: &str) -> Result<url::Url> {
    let raw = raw.trim();
    let parsed = match url::Url::parse(raw) {
        // `localhost:3000/x` parses as scheme "localhost". What follows the colon
        // tells a port from a real scheme.
        Ok(u)
            if u.cannot_be_a_base()
                && !matches!(u.scheme(), "javascript" | "data" | "blob" | "about")
                && u.path().starts_with(|c: char| c.is_ascii_digit()) =>
        {
            url::Url::parse(&format!("https://{raw}"))
        }
        Err(url::ParseError::RelativeUrlWithoutBase) => url::Url::parse(&format!("https://{raw}")),
        other => other,
    };
    let u = parsed.map_err(|e| Error::bad(format!("invalid url {raw:?}: {e}")))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(Error::bad(format!("{}: urls are not allowed", u.scheme())));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(Error::bad("urls must not contain credentials"));
    }
    Ok(u)
}

/// Fails when an account may not be used on a page.
pub(crate) fn check_site(a: &airlock_vault::Account, url: &url::Url) -> Result<()> {
    if a.covers(url.host_str().unwrap_or_default()) {
        return Ok(());
    }
    Err(Error::new(
        Code::OriginBlocked,
        format!(
            "account {:?} may only be used on: {}",
            a.alias,
            a.sites.join(", ")
        ),
    )
    .hint("open a separate session without an account for other sites"))
}

impl Session {
    /// Runs steps in order, stopping at the first failure, then reports what
    /// changed on the page.
    pub async fn act(
        self: &Arc<Self>,
        steps: &[Step],
        max_chars: Option<usize>,
    ) -> Result<ActOutcome> {
        self.act_in(None, steps, max_chars).await
    }

    /// The same in the tab that is named, whichever is the active one. That one stays it, so
    /// several agents can work in a session without getting in each other's way.
    pub async fn act_in(
        self: &Arc<Self>,
        tab: Option<&str>,
        steps: &[Step],
        max_chars: Option<usize>,
    ) -> Result<ActOutcome> {
        if steps.is_empty() || steps.len() > MAX_STEPS {
            return Err(Error::bad(format!("give between 1 and {MAX_STEPS} steps")));
        }
        for s in steps {
            // Or it would happen in another tab than the one that was meant.
            if s.tab.is_some() && !matches!(s.action.as_str(), "switch_tab" | "close_tab") {
                return Err(
                    Error::bad(format!("{} takes no tab; nothing was done", s.action))
                        .hint("give tab beside session, for all steps of the call"),
                );
            }
        }
        let named = tab.map(tab_id).transpose()?;
        let mut seen = self.op.lock().await;
        let mut turned;
        let before = {
            let mut st = self.state.lock();
            if let Some(t) = named.filter(|t| !st.tabs.contains_key(t)) {
                return Err(no_tab(&st, t));
            }
            st.named = named;
            if let Some(t) = named.and_then(|t| st.tabs.get_mut(&t)) {
                t.by_name = true;
            }
            st.calling = true;
            turned = st.turn_to_named();
            let now = std::time::Instant::now();
            st.last_used = now;
            st.consent.until = Some(now + *self.patience.lock());
            // From here on, what happens in the tab of an earlier call is not this one's doing.
            let tab = st.in_use();
            st.at = tab;
            let page = st.tabs.get(&tab);
            (tab, page.map(|t| (t.navigations, t.url.clone())))
        };

        // Runs even if the caller cancels us halfway.
        struct Reset<'a>(&'a Session);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                let mut st = self.0.state.lock();
                st.dialog = DialogAnswer::Dismiss;
                st.last_used = std::time::Instant::now();
                st.acting = false;
                st.leave_named();
                if st.download_quota > 0 {
                    st.download_quota = 0;
                    drop(st);
                    self.0.cdp.send(
                        None,
                        "Browser.setDownloadBehavior",
                        json!({ "behavior": "deny", "browserContextId": self.0.context_id, "eventsEnabled": true }),
                    );
                }
            }
        }
        let _reset = Reset(self);
        self.state.lock().acting = true;

        // What a step names may be meant to come from an earlier one.
        let brings = |s: &Step| matches!(s.action.as_str(), "click" | "press" | "check" | "select");
        let waits = |s: &Step| !matches!(s.action.as_str(), "type" | "scroll" | "hover");
        let named: Vec<_> = (1..steps.len())
            .filter(|i| {
                steps[..*i]
                    .iter()
                    .rev()
                    .find(|s| waits(s))
                    .is_some_and(brings)
            })
            .filter_map(|i| steps[i].name.as_deref())
            .collect();
        let already = if named.is_empty() {
            HashSet::new()
        } else {
            self.named_already(&named).await
        };

        let mut error: Option<Error> = None;
        let mut done = 0;
        for step in steps {
            // Waiting for the user is all that makes sense while they are busy here.
            if step.action != "ask_user"
                && let Err(e) = self.unpaused().await.and_then(|()| self.agents_turn())
            {
                error = Some(e);
                break;
            }
            let asking = {
                let st = self.state.lock();
                st.dialog_waits()
            };
            if asking {
                let answered = self.answers_in().await;
                // The user can have taken over meanwhile.
                let free = || match step.action.as_str() {
                    "ask_user" => Ok(()),
                    _ => self.agents_turn(),
                };
                if let Err(e) = answered.and_then(|()| free()) {
                    error = Some(e);
                    break;
                }
            }
            if !turned {
                turned = self.state.lock().turn_to_named();
            }
            let acts = !matches!(step.action.as_str(), "wait" | "scroll" | "ask_user");
            {
                let st = &mut *self.state.lock();
                st.at = st.in_use();
                st.consent.begin(acts);
            }
            self.set_dialog(step);
            // Later steps that only fill fields don't need a full settle between them.
            let quick = steps.get(done + 1).is_some_and(|next| {
                matches!(step.action.as_str(), "type" | "select")
                    && !step.submit
                    && matches!(next.action.as_str(), "type" | "select" | "check")
            });
            if step.download {
                self.allow_downloads(true).await;
            }
            let result = tokio::select! {
                r = self.consented_step(step, quick, &already) => r,
                () = self.probe() => unreachable!("goes on for ever"),
            };
            if step.download {
                self.finish_downloads().await;
            }
            match result {
                Ok(()) => done += 1,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        let mut text = match &error {
            None if steps.len() == 1 => "ok\n".to_string(),
            None => format!("ok: {done} steps\n"),
            Some(e) => {
                let mut s = format!(
                    "FAILED at step {} of {} ({}): {e}\n",
                    done + 1,
                    steps.len(),
                    steps[done].action
                );
                if let Some(h) = &e.hint {
                    let _ = writeln!(s, "hint: {h}");
                }
                s
            }
        };

        // Report the page even after a failure: it usually explains the failure.
        match self
            .report(&mut seen, before, max_chars, error.as_ref())
            .await
        {
            Ok(page) => text.push_str(&page),
            Err(e) => {
                let _ = writeln!(text, "page unavailable: {e}");
                error.get_or_insert(e);
            }
        }
        self.save_account_soon();
        Ok(ActOutcome { text, error })
    }

    fn set_dialog(&self, step: &Step) {
        self.state.lock().dialog = match step.dialog {
            Some(DialogChoice::Accept) => DialogAnswer::Accept(step.text.clone()),
            _ => DialogAnswer::Dismiss,
        };
    }

    /// Runs a step and waits for the user if it raised a question on the way: a dialog,
    /// or requests.
    async fn consented_step(
        self: &Arc<Self>,
        step: &Step,
        quick: bool,
        already: &HashSet<String>,
    ) -> Result<()> {
        let answers = self.state.lock().consent.answers;
        let done = self.step(step, quick, already).await;
        // What the user allows meanwhile starts only then, whether they still think now or
        // have just answered.
        let stopped = {
            let st = self.state.lock();
            st.held().is_some() || st.consent.answers != answers
        };
        if stopped {
            self.answers_in().await?;
            let tab = self.state.lock().in_use();
            if let Ok(tab) = self.usable_tab(tab) {
                self.after_action(tab, None).await;
            }
        }
        match self.state.lock().consent.refused.take() {
            Some(e) => Err(e),
            None => done,
        }
    }

    /// Waits until the user has answered what stops the page, for as long as this tool
    /// call can.
    pub(crate) async fn answers_in(&self) -> Result<()> {
        loop {
            let (dialog, left, what) = {
                let st = self.state.lock();
                let Some(what) = st.held() else {
                    return Ok(());
                };
                let dialog = st.dialog_waits();
                (dialog, st.consent.patience(), what.to_string())
            };
            if left.is_zero() {
                return Err(if dialog {
                    crate::session::dialog_is_up()
                } else {
                    Error::new(
                        Code::AwaitingUser,
                        format!("the step was done, but the page waits for the user to approve a request: {what}"),
                    )
                    .hint("the request goes out as soon as the user agrees; do not repeat the step, use wait to look again")
                });
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    /// What kind of sensitive thing activating an element would be, if any.
    fn sensitive(&self, facts: &Value, enter: bool) -> Option<Kind> {
        let e = guard::Element { facts, enter };
        match self.guard() {
            Some(mode) => guard::element(&e, mode),
            None if self.interactive => None,
            // Without an account there is little to lose except money.
            None => guard::element(&e, airlock_vault::Guard::Sensitive).filter(|k| {
                let card = facts["form"]["hasPayment"] == true || facts["payframe"] == true;
                *k == Kind::Payment && card
            }),
        }
    }

    /// Gets the user's agreement to activating an element. `n` is 0 for the focused one.
    async fn agree(
        self: &Arc<Self>,
        tab: u32,
        action: &str,
        frame: &str,
        n: u32,
        kind: Kind,
        spot: Option<(f64, f64)>,
    ) -> Result<()> {
        let look = async || -> Result<(Value, PageSays)> {
            let facts = if n == 0 {
                "activeFacts()".to_string()
            } else {
                format!("factsOf({n})")
            };
            // In one go, so that all of it belongs together.
            let v = format!(
                "(({{facts}}) => ({{facts, says: __airlock.summary({n}), at: [__airlock.doc, document.URL]}}))({}.{facts})",
                self.library()
            );
            let mut v = self.page_eval(tab, frame, &v).await?;
            self.finish_cuts(&mut v).await;
            let says = PageSays {
                label: v["facts"]["name"].as_str().unwrap_or_default().to_string(),
                fields: serde_json::from_value(v["says"]["fields"].clone()).unwrap_or_default(),
                context: v["says"]["context"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            };
            let f = &v["facts"];
            let place = json!([v["at"], f["href"], f["form"]["action"], f["form"]["method"]]);
            Ok((place, says))
        };
        // What the user agrees to: this element here, with these contents around it.
        // Only one-time codes that do not show may change by themselves.
        let essence = |(place, p): &(Value, PageSays)| {
            let lasting = |k: &str| !(k.ends_with("page)") && redact::is_one_time(k));
            let fields: Vec<_> = p.fields.iter().filter(|(k, _)| lasting(k)).collect();
            json!([frame, n, place, p.label, p.context, fields]).to_string()
        };
        let before = look().await?;
        let q = Question {
            action: action.into(),
            page: before.1.clone(),
            ..self.question_in(tab, before.0[0][1].as_str())?
        };
        let key = format!("{kind:?} {action} {}", essence(&before));
        self.consent(tab, kind, q, key, spot).await?;
        if essence(&look().await?) != essence(&before) {
            return Err(Error::new(
                Code::StaleRef,
                "the page changed while the user was being asked",
            )
            .hint("look at the page again and repeat the step if it still makes sense"));
        }
        Ok(())
    }

    /// A question about something in a tab, whose document may be another site's frame.
    fn question_in(&self, tab: u32, document: Option<&str>) -> Result<Question> {
        let top = self.question(&self.with_tab(tab, |t| t.url.clone())?);
        let own = self.question(document.unwrap_or_default());
        // Frames without an address belong to the page around them.
        if own.host.is_empty() || own.host == top.host {
            return Ok(top);
        }
        Ok(Question {
            inside: Some(top.host),
            ..own
        })
    }

    /// Gets the user's agreement, or an error that tells the agent what to do.
    pub(crate) async fn consent(
        self: &Arc<Self>,
        tab: u32,
        kind: Kind,
        q: Question,
        key: String,
        spot: Option<(f64, f64)>,
    ) -> Result<()> {
        if self.guard() == Some(airlock_vault::Guard::ReadOnly) && kind != Kind::Handoff {
            return Err(self.read_only(kind));
        }
        if self.state.lock().consent.granted(kind) {
            return Ok(());
        }
        let needed = !self.approvals.stands(&self.id, kind, &q.host)
            && self.approvals.anybody_there()
            && !self.approvals.known(&self.id, &key);
        let picture = if needed && kind != Kind::Handoff {
            self.picture(tab, spot).await.ok()
        } else {
            None
        };
        let q = Question {
            kind: Some(kind),
            ..q
        };
        let wait = self.state.lock().consent.patience();
        let got = self.ask(q, key, picture, Some(wait)).await;
        if let Some(e) = crate::session::refusal(got, kind) {
            return Err(e);
        }
        self.agents_turn()?;
        self.state.lock().consent.give(kind, tab);
        Ok(())
    }

    async fn picture(self: &Arc<Self>, tab: u32, spot: Option<(f64, f64)>) -> Result<Picture> {
        let data = self.capture(tab).await?;
        let sid = self.tab_sid(tab)?;
        let m = self
            .cdp
            .call(Some(&sid), "Page.getLayoutMetrics", json!({}))
            .await?;
        let v = &m["cssVisualViewport"];
        let size = |k: &str| v[k].as_f64().filter(|n| *n > 0.0);
        let spot = spot
            .zip(size("clientWidth").zip(size("clientHeight")))
            .map(|((x, y), (w, h))| (x / w, y / h));
        Ok(Picture { data, spot })
    }

    /// A JPEG of the tab with secrets covered.
    async fn capture(self: &Arc<Self>, tab: u32) -> Result<String> {
        let sid = self.tab_sid(tab)?;
        let _mask = self.mask_secrets(tab).await?;
        let mut tries = 0;
        let mut r = loop {
            // A tab behind another one draws no frames, and a capture waits for the
            // next frame.
            self.cdp.send(Some(&sid), "Page.bringToFront", json!({}));
            let shot = self.cdp.call_with_timeout(
                Some(&sid),
                "Page.captureScreenshot",
                json!({ "format": "jpeg", "quality": 60, "optimizeForSpeed": true }),
                Duration::from_secs(5),
            );
            match shot.await {
                Err(airlock_cdp::CdpError::Timeout(_)) if tries < 2 => tries += 1,
                r => break r?,
            }
        };
        match r["data"].take() {
            Value::String(s) => Ok(s),
            _ => Err(Error::new(Code::Internal, "no picture")),
        }
    }

    /// Copies files aside, so that what is uploaded is what the user agreed to.
    /// The last part of the result stands for their contents.
    async fn set_aside(&self, files: &[PathBuf]) -> Result<(Vec<FileInfo>, Vec<PathBuf>, String)> {
        const MAX: u64 = 1 << 30;
        let ours = crate::config::data_dir();
        let files = files.to_vec();
        let (dir, info, copies, digest) = crate::account::blocking(move || {
            let mut digest = Sha256::new();
            let dir = tempfile::Builder::new()
                .prefix("airlock-upload-")
                .tempdir()?;
            let (mut info, mut copies, mut total) = (Vec::new(), Vec::new(), 0);
            for (i, f) in files.iter().enumerate() {
                let bad = |why: &str| {
                    let e = std::io::Error::other(format!("{}: {why}", f.display()));
                    airlock_vault::Error::Io(e)
                };
                if !f.is_absolute() {
                    return Err(bad("give the full path"));
                }
                let real = f.canonicalize().map_err(|_| bad("cannot be read"))?;
                let inside = ours.canonicalize().is_ok_and(|o| real.starts_with(o));
                let downloads = crate::config::data_dir().join("downloads");
                let fetched = downloads.canonicalize().is_ok_and(|d| real.starts_with(d));
                if inside && !fetched {
                    return Err(bad("belongs to Airlock"));
                }
                let size = std::fs::metadata(&real).map_err(|_| bad("cannot be read"))?;
                if !size.is_file() {
                    return Err(bad("is not a file"));
                }
                total += size.len();
                if total > MAX {
                    return Err(bad("too large to upload"));
                }
                // One folder each, since names may repeat.
                let to = dir.path().join(i.to_string());
                std::fs::create_dir(&to)?;
                let to = to.join(real.file_name().ok_or_else(|| bad("has no name"))?);
                let size = std::fs::copy(&real, &to).map_err(|_| bad("cannot be read"))?;
                digest.update(size.to_le_bytes());
                std::io::copy(&mut std::fs::File::open(&to)?, &mut digest)?;
                // The user has to see where a link really leads.
                let path = real.display().to_string();
                let path = path.strip_prefix(r"\\?\").unwrap_or(&path).to_string();
                info.push(FileInfo { path, size });
                copies.push(to);
            }
            Ok((dir, info, copies, format!("{:x}", digest.finalize())))
        })
        .await
        .map_err(|e| Error::bad(e.message))?;
        self.state.lock().uploads.push(dir);
        Ok((info, copies, digest))
    }

    async fn upload(self: &Arc<Self>, tab: u32, s: &Step, r: &FrameRef) -> Result<()> {
        if s.files.is_empty() || s.files.len() > 20 {
            return Err(Error::bad("upload needs files, at most 20"));
        }
        let v = self
            .on_element(tab, s, r, &format!("factsOf({})", r.n))
            .await?;
        if self.guard() == Some(airlock_vault::Guard::ReadOnly) {
            return Err(self.read_only(Kind::Upload));
        }
        let field = v["facts"]["type"] == "file";
        if !field && let Some(kind) = self.sensitive(&v["facts"], false) {
            // It is a button after all, whatever it is said to be.
            self.agree(tab, "Click", &r.frame, r.n, kind, None).await?;
        }
        if !self.approvals.anybody_there() {
            let nobody = crate::session::refusal(Outcome::NobodyThere, Kind::Upload);
            return Err(nobody.expect("a refusal"));
        }
        let (info, copies, digest) = self.set_aside(&s.files).await?;
        let q = Question {
            action: "Upload files".into(),
            page: PageSays {
                label: v["facts"]["name"].as_str().unwrap_or_default().into(),
                ..Default::default()
            },
            ..self.question(&self.with_tab(tab, |t| t.url.clone())?)
        };
        let key = format!("upload {} {} {} {info:?} {digest}", r.frame, r.n, q.url);
        let q = Question { files: info, ..q };
        if let Err(e) = self.consent(tab, Kind::Upload, q, key, None).await {
            self.state.lock().uploads.pop();
            return Err(e);
        }
        if field {
            self.watch(tab, false);
            return self.set_files(tab, r, &copies).await;
        }
        self.agents_turn()?;
        // A button that opens a file chooser.
        self.state.lock().chooser = Some((tab, copies));
        let clicked = async {
            let (x, y, _) = self.locate(tab, s, r).await?;
            self.mouse(tab, x, y, 1).await?;
            for _ in 0..60 {
                if self.state.lock().chooser.is_none() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(Error::new(
                Code::InvalidValue,
                "that element did not ask for a file",
            ))
        };
        let done = clicked.await;
        self.state.lock().chooser = None;
        done
    }

    async fn ask_user(self: &Arc<Self>, tab: u32, s: &Step) -> Result<()> {
        let text = s.text.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let text =
            text.ok_or_else(|| Error::bad("ask_user needs text: what the user should do"))?;
        let q = Question {
            action: "The agent asks you to do something in the page".into(),
            message: Some(self.clip(text, 2000)),
            ..self.question(&self.with_tab(tab, |t| t.url.clone())?)
        };
        // What happens meanwhile is the user's doing.
        let key = {
            let mut st = self.state.lock();
            st.acting = false;
            st.control.asked = Some(tab);
            st.control.asked_home = st.named.is_none();
            // Others can ask the same in their tabs. The active one can have become another
            // until the step is repeated.
            match st.named {
                Some(_) => format!("handoff in t{tab}: {text}"),
                None => format!("handoff {text}"),
            }
        };
        let done = self.consent(tab, Kind::Handoff, q, key, None);
        let done = done.await;
        let mut st = self.state.lock();
        st.acting = true;
        // They can still come to it later.
        if !matches!(&done, Err(e) if e.code == Code::AwaitingUser) {
            st.control.asked = None;
        }
        // They may have looked at others meanwhile.
        if st.turn_to_named() && st.named.is_some() && st.tabs.contains_key(&tab) {
            st.active = tab;
        }
        done
    }

    async fn report(
        &self,
        seen: &mut std::collections::HashMap<u32, crate::snapshot::PageView>,
        before: (u32, Option<(u64, String)>),
        max_chars: Option<usize>,
        error: Option<&Error>,
    ) -> Result<String> {
        let max = max_chars.unwrap_or(DEFAULT_MAX_CHARS).clamp(200, 200_000);
        let (tab, named) = {
            let st = self.state.lock();
            (st.in_use(), st.named)
        };
        if tab == 0 {
            let mut out = String::new();
            for n in self.take_notices(tab, named) {
                let _ = writeln!(out, "notice: {}", n.text);
            }
            if self.is_empty() {
                return Ok(out + "no tab is open; use navigate to open one\n");
            }
            return Ok(out + &self.tab_line());
        }
        let tab = self.usable_tab(tab)?;
        let view = self.read_page(tab).await?;
        let (navs, status) = self.with_tab(tab, |t| (t.navigations, t.status))?;
        let moved = tab != before.0 || before.1.as_ref().is_none_or(|(n, _)| *n != navs);
        let mut head = self.elsewhere(tab);
        if moved {
            let _ = write!(head, "now on t{tab}");
            if let Some(s) = status {
                let _ = write!(head, " (HTTP {s})");
            }
            head.push('\n');
        }
        let mut body = String::new();
        self.preamble(&view, (tab, named), &mut head, &mut body);
        if let Some(d) = error
            .and_then(|e| e.page_detail.as_deref())
            .filter(|d| !d.is_empty())
        {
            let _ = writeln!(body, "about the failed step: {d}");
        }
        let _t = timed("diff");
        let diff = (!moved)
            .then(|| seen.get(&tab).and_then(|old| view.diff_from(old, max)))
            .flatten();
        match diff {
            Some(d) => {
                head.push_str("page content below shows only changes since you last looked\n");
                body.push_str(&d);
            }
            None => {
                body.push_str(&view.full(0, max));
            }
        }
        seen.insert(tab, view);
        let st = self.state.lock();
        seen.retain(|t, _| st.tabs.contains_key(t));
        drop(st);
        Ok(head + &untrusted(&body))
    }

    /// Everything that precedes page content. What we know goes to `head`; what
    /// the page said goes to `body`.
    fn preamble(
        &self,
        view: &crate::snapshot::PageView,
        (tab, named): (u32, Option<u32>),
        head: &mut String,
        body: &mut String,
    ) {
        for n in self.take_notices(tab, named) {
            let _ = writeln!(head, "notice: {}", n.text);
            if let Some(p) = n.page {
                let _ = writeln!(body, "{}", p.told(self));
            }
        }
        head.push_str(&self.tab_line());
        head.push_str(&view.header());
        let _ = writeln!(body, "title: {}", view.title);
    }

    /// Says so if this is not about the active tab.
    fn elsewhere(&self, tab: u32) -> String {
        match self.state.lock().home() {
            0 => String::new(),
            home if home == tab => String::new(),
            home => format!("this is t{tab}; the active tab is still t{home}\n"),
        }
    }

    pub async fn observe(self: &Arc<Self>, o: &ObserveOptions) -> Result<Observation> {
        let named = o.tab.as_deref().map(tab_id).transpose()?;
        let max = o.max_chars.unwrap_or(DEFAULT_MAX_CHARS).clamp(200, 200_000);
        let mut seen = self.op.lock().await;
        self.agents_turn()?;
        let home = self.state.lock().home();
        let tab = self.usable_tab(named.unwrap_or(home))?;
        if named.is_some() {
            self.with_tab(tab, |t| t.by_name = true)?;
        }
        match o.mode {
            ObserveMode::Network => {
                self.bodies_ready().await;
                self.refresh_secrets().await;
                self.observe_network(o, named, max).map(Observation::Text)
            }
            ObserveMode::Screenshot => Ok(Observation::Image {
                data: self.capture(tab).await?,
                mime: "image/jpeg",
            }),
            ObserveMode::Page | ObserveMode::Diff if o.target.is_some() => {
                let target = o.target.as_deref().unwrap_or_default();
                self.refresh_secrets().await;
                self.describe(tab, target, max).await.map(Observation::Text)
            }
            ObserveMode::Page | ObserveMode::Diff => {
                let view = self.read_page(tab).await?;
                let (mut head, mut body) = (self.elsewhere(tab), String::new());
                self.preamble(&view, (tab, named), &mut head, &mut body);
                let diff = (o.mode == ObserveMode::Diff)
                    .then(|| seen.get(&tab).and_then(|old| view.diff_from(old, max)))
                    .flatten();
                body.push_str(&match (&o.find, diff) {
                    (Some(q), _) => view.find(q, o.offset, max),
                    (None, Some(d)) => d,
                    (None, None) => view.full(o.offset, max),
                });
                seen.insert(tab, view);
                Ok(Observation::Text(head + &untrusted(&body)))
            }
        }
    }

    fn observe_network(&self, o: &ObserveOptions, tab: Option<u32>, max: usize) -> Result<String> {
        let st = self.state.lock();
        let Some(id) = o.id else {
            let find = o.find.as_deref().unwrap_or_default().to_lowercase();
            let mut lines: Vec<String> = st
                .net
                .list()
                .rev()
                .filter(|e| tab.is_none_or(|t| t == e.tab))
                .map(|e| (e, self.scrub(redact::whole_url(&e.url))))
                .filter(|(_, url)| url.to_lowercase().contains(&find))
                .map(|(e, url)| {
                    format!(
                        "id={} t{} {} {} {} ({} bytes) {}",
                        e.id,
                        e.tab,
                        e.method,
                        e.status,
                        clip(&url, 200),
                        e.size,
                        self.clip(&e.shape, 300)
                    )
                })
                .skip(o.offset)
                .collect();
            if lines.is_empty() {
                return Ok("no matching JSON responses captured\n".into());
            }
            let mut out = String::new();
            let total = lines.len();
            for (i, l) in lines.drain(..).enumerate() {
                if out.len() + l.len() > max && i > 0 {
                    let _ = writeln!(
                        out,
                        "(… {} more; continue with offset={})",
                        total - i,
                        o.offset + i
                    );
                    break;
                }
                out.push_str(&l);
                out.push('\n');
            }
            return Ok(untrusted(&out));
        };
        let e = st
            .net
            .get(id)
            .ok_or_else(|| Error::bad(format!("no captured response with id {id}")))?;
        if let Some(t) = tab.filter(|t| *t != e.tab) {
            let told = format!("response {id} is from tab t{}, not t{t}", e.tab);
            return Err(Error::new(Code::WrongTab, told).hint("leave out tab, or name that one"));
        }
        let body = e
            .body
            .clone()
            .ok_or_else(|| Error::bad("that response was too large to keep"))?;
        drop(st);
        let mut v: Value = serde_json::from_str(&body)
            .map_err(|_| Error::bad("that response is not valid JSON"))?;
        redact::json(&mut v);
        let v = match o.path.as_deref() {
            Some(p) => select(&v, p).ok_or_else(|| Error::bad(format!("nothing at path {p:?}")))?,
            None => v,
        };
        // Before cutting, or the pieces would give away what the whole does not.
        let s = self.scrub(v.to_string());
        let chunk: String = s.chars().skip(o.offset).take(max).collect();
        let shown = o.offset + chunk.chars().count();
        let total = s.chars().count();
        let tail = if shown < total {
            format!(
                "\n(… {} more characters; continue with offset={shown}, or narrow with path)\n",
                total - shown
            )
        } else {
            "\n".into()
        };
        Ok(untrusted(&format!("{chunk}{tail}")))
    }

    async fn step(
        self: &Arc<Self>,
        s: &Step,
        quick: bool,
        already: &HashSet<String>,
    ) -> Result<()> {
        if s.name.is_some() && s.action != "click" {
            return Err(Error::bad("name goes with click only; use ref"));
        }
        if s.name.is_some() && s.target.is_some() {
            return Err(Error::bad("give ref or name, not both"));
        }
        if s.nth == Some(0) || s.nth.is_some() && s.name.is_none() && s.action != "select" {
            return Err(Error::bad(
                "nth counts from 1, and goes with select, or click with name",
            ));
        }
        // Navigation is how one recovers from a crashed or missing tab.
        if s.action == "navigate" {
            return self.navigate(s).await;
        }
        // The user may be steering already, and looking at another.
        let tab = self.state.lock().in_use();
        let tab = self.usable_tab(tab)?;
        self.watch(tab, true);
        // The frame that was acted on is the one whose reaction matters.
        let mut acted: Option<String> = None;
        match s.action.as_str() {
            "click" => {
                let mut s = s.clone();
                if let Some(name) = &s.name {
                    s.target = Some(self.find_named(tab, name, s.nth, already).await?);
                }
                let r = self.need_ref(tab, &s).await?;
                self.click(tab, &s, &r).await?;
                acted = Some(r.frame);
            }
            "hover" => {
                let r = self.need_ref(tab, s).await?;
                let (x, y, _) = self.locate(tab, s, &r).await?;
                self.mouse(tab, x, y, 0).await?;
            }
            "type" => {
                let r = self.need_ref(tab, s).await?;
                self.refuse_password(tab, &r.frame, &format!("factsOf({})", r.n))
                    .await?;
                self.type_text(tab, s, &r).await?;
                acted = Some(r.frame);
            }
            "select" => {
                let r = self.need_ref(tab, s).await?;
                self.watch(tab, false);
                let wanted = match (&s.values, &s.text) {
                    (Some(v), _) if !v.is_empty() => v.clone(),
                    (_, Some(t)) => vec![t.clone()],
                    _ => return Err(Error::bad("select needs values")),
                };
                if s.nth.is_some() && wanted.len() > 1 {
                    return Err(Error::bad("nth goes with one value only"));
                }
                let facts = format!("factsOf({})", r.n);
                if self.on_element(tab, s, &r, &facts).await?["facts"]["tag"] != "select" {
                    // Settles by itself, since what it chooses often fills the next list.
                    return self.choose(tab, s, &wanted).await;
                }
                let nth = json!(s.nth);
                let call = format!("selectOption({}, {}, {nth})", r.n, json!(wanted));
                self.on_element(tab, s, &r, &call).await?;
                acted = Some(r.frame);
            }
            "upload" => {
                let r = self.need_ref(tab, s).await?;
                self.upload(tab, s, &r).await?;
                acted = Some(r.frame);
            }
            "ask_user" => {
                self.ask_user(tab, s).await?;
            }
            "sign_in" => {
                self.sign_in_again(tab).await?;
            }
            "check" => {
                let r = self.need_ref(tab, s).await?;
                let want = s.checked.unwrap_or(true);
                let call = format!("checkedState({})", r.n);
                if self.on_element(tab, s, &r, &call).await?["checked"] == want {
                    return Ok(());
                }
                {
                    self.click(tab, s, &r).await?;
                    self.settle(tab, Some(&r.frame), ACTION_CAP).await;
                    if let Ok(v) = self.on_element(tab, s, &r, &call).await
                        && v["checked"] != want
                    {
                        return Err(Error::new(
                            Code::InvalidValue,
                            "the control did not change state",
                        ));
                    }
                    return Ok(());
                }
            }
            "press" => {
                let chord = Chord::parse(
                    s.key
                        .as_deref()
                        .ok_or_else(|| Error::bad("press needs key"))?,
                )?;
                let sid = match &s.target {
                    Some(_) => {
                        let r = self.need_ref(tab, s).await?;
                        let v = self
                            .page_call(tab, &r.frame, &format!("focusOnly({})", r.n))
                            .await?;
                        let r_name = s.target.as_deref().unwrap_or_default();
                        if let Some(e) = self.page_error(v, r_name).await {
                            return Err(e);
                        }
                        r.sid
                    }
                    None => self.tab_sid(tab)?,
                };
                self.check_press(tab, &chord).await?;
                self.press(tab, &sid, &chord).await?;
            }
            "scroll" => {
                let dir = s.direction.as_deref().unwrap_or("down");
                if !matches!(dir, "up" | "down" | "top" | "bottom" | "to") {
                    return Err(Error::bad("direction must be up, down, top, bottom or to"));
                }
                let pages = s.pages.unwrap_or(1.0).clamp(0.1, 20.0);
                if dir == "to" && s.target.is_none() {
                    return Err(Error::bad("scroll to needs ref"));
                }
                let (frame, n) = match &s.target {
                    Some(_) => {
                        let r = self.need_ref(tab, s).await?;
                        (r.frame, r.n)
                    }
                    None => (self.with_tab(tab, |t| t.main_frame.clone())?, 0),
                };
                let call = if dir == "to" {
                    format!("reveal({n})")
                } else {
                    format!("scrollBy({n}, {}, {pages})", json!(dir))
                };
                let v = self.page_call(tab, &frame, &call).await?;
                let what = s.target.as_deref().unwrap_or("the page");
                if let Some(e) = self.page_error(v.clone(), what).await {
                    return Err(e);
                }
                if v["moved"] == 0 {
                    self.notice(format!(
                        "already at the {} of the scroll area",
                        if dir == "up" || dir == "top" {
                            "top"
                        } else {
                            "bottom"
                        }
                    ));
                }
            }
            "back" | "forward" => {
                let sid = self.tab_sid(tab)?;
                let by = if s.action == "back" { -1 } else { 1 };
                let Some(entry) = self.history_entry(&sid, by).await? else {
                    return Err(Error::bad(format!("no page to go {} to", s.action)));
                };
                self.expect_navigation(tab)?;
                self.cdp
                    .call(
                        Some(&sid),
                        "Page.navigateToHistoryEntry",
                        json!({ "entryId": entry }),
                    )
                    .await?;
                self.wait_for_page(tab).await;
                return Ok(());
            }
            "reload" => {
                let sid = self.tab_sid(tab)?;
                self.set_visual(s.visual);
                if self.with_tab(tab, |t| t.posted)? {
                    self.notice("this page was the answer to a form, so its address was opened again instead of sending the form twice");
                    let url = self.with_tab(tab, |t| t.url.clone())?;
                    return self.navigate_tab(tab, &parse_web_url(&url)?).await;
                }
                self.expect_navigation(tab)?;
                self.cdp.call(Some(&sid), "Page.reload", json!({})).await?;
                self.wait_for_page(tab).await;
                return Ok(());
            }
            "wait" => return self.wait(tab, s).await,
            "switch_tab" => {
                let id = parse_tab(s)?;
                let mut st = self.state.lock();
                if !st.tabs.contains_key(&id) {
                    return Err(no_tab(&st, id));
                }
                st.active = id;
                return Ok(());
            }
            "close_tab" => {
                let id = if s.tab.is_some() { parse_tab(s)? } else { tab };
                let target = self.with_tab(id, |t| t.target_id.clone())?;
                self.close_target(id, &target).await?;
                return Ok(());
            }
            other => {
                return Err(Error::bad(format!("unknown action {other:?}")).hint(
                    "actions: navigate click type select check press hover scroll wait upload ask_user sign_in back forward reload switch_tab close_tab",
                ));
            }
        }
        if quick {
            self.settle_briefly(tab, acted.as_deref(), ACTION_CAP).await;
        } else {
            self.after_action(tab, acted.as_deref()).await;
        }
        Ok(())
    }

    /// Settles the tab that was acted on, then any tab it opened.
    pub(crate) async fn after_action(&self, tab: u32, frame: Option<&str>) {
        let settled = self.settle(tab, frame, ACTION_CAP).await;
        // A navigation deserves more patience than an in-page update.
        let navigating = self.with_tab(tab, |t| !t.dom_ready).unwrap_or(false);
        if settled.timed_out && navigating {
            self.wait_for_page(tab).await;
        }
        let active = self.state.lock().in_use();
        if active != tab && active != 0 {
            self.wait_for_page(active).await;
        }
    }

    pub(crate) async fn wait_for_page(&self, tab: u32) {
        if self.settle(tab, None, NAV_CAP).await.timed_out {
            self.notice("the page is still loading");
        }
    }

    /// Gives a download that was asked for time to start and finish.
    async fn finish_downloads(&self) {
        for i in 0..1200 {
            let started = self.state.lock().download_quota < crate::session::MAX_DOWNLOADS;
            if !self.downloading() && (started || i > 20) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if self.downloading() {
            self.notice("a download is still running; it will be reported when it finishes");
        }
        self.state.lock().download_quota = 0;
        // Denying now would cancel a file that is still arriving.
        if !self.downloading() {
            self.allow_downloads(false).await;
        }
    }

    fn set_visual(&self, visual: Option<bool>) {
        {
            let mut st = self.state.lock();
            match visual {
                Some(v) if v != st.visual => st.visual = v,
                _ => return,
            }
        }
        self.update_resource_rules();
    }

    pub(crate) fn update_resource_rules(&self) {
        let sids = {
            let st = self.state.lock();
            // Frames of other sites have their own.
            let frames = st.tabs.values().flat_map(|t| t.frames.values());
            frames
                .map(|f| f.sid.clone())
                .collect::<std::collections::HashSet<_>>()
        };
        for sid in sids {
            self.apply_resource_rules(&sid);
        }
    }

    async fn navigate(self: &Arc<Self>, s: &Step) -> Result<()> {
        let url = parse_web_url(
            s.url
                .as_deref()
                .ok_or_else(|| Error::bad("navigate needs url"))?,
        )?;
        if let Some(a) = self.pinned() {
            check_site(a, &url)?;
            if let Some(kind) = guard::get(url.as_str(), true) {
                let q = Question {
                    action: "Open an address".into(),
                    page: PageSays {
                        label: self.url(url.as_str(), 500),
                        ..Default::default()
                    },
                    ..self.question(url.as_str())
                };
                let (tab, key) = {
                    let st = self.state.lock();
                    let tab = st.in_use();
                    let key = match st.named {
                        Some(_) => format!("open in t{tab}: {url}"),
                        None => format!("open {url}"),
                    };
                    (tab, key)
                };
                self.consent(tab, kind, q, key, None).await?;
                self.agents_turn()?;
            }
        }
        self.set_visual(s.visual);
        let tab = self.state.lock().in_use();
        let tab = match self.usable_tab(tab) {
            Ok(_) if s.new_tab => self.new_tab().await?,
            Ok(t) if self.with_tab(t, |t| t.hung)? => self.replace_tab(t).await?,
            Ok(t) => t,
            Err(e) if e.code == Code::PageCrashed => self.replace_tab(tab).await?,
            Err(e) if e.code == Code::TabNotFound => self.new_tab().await?,
            Err(e) => return Err(e),
        };
        self.navigate_tab(tab, &url).await?;
        self.sign_in_if_asked(tab, &url).await
    }

    pub(crate) async fn navigate_tab(&self, tab: u32, url: &url::Url) -> Result<()> {
        let sid = self.tab_sid(tab)?;
        let mark = self.egress.denial_mark();
        if let Some(h) = url.host_str() {
            self.egress.visiting(h);
        }
        self.expect_navigation(tab)?;
        self.state.lock().blocked_host = None;
        let answered = timed("navigate");
        let r = self
            .cdp
            .call(
                Some(&sid),
                "Page.navigate",
                json!({ "url": url.as_str(), "transitionType": "typed" }),
            )
            .await;
        drop(answered);
        if r.is_err() || r.as_ref().is_ok_and(|r| r["loaderId"].is_null()) {
            // Failed, or moved within the same document: nothing will load.
            self.navigation_over(tab);
        }
        let r = r?;
        if let Some(err) = r["errorText"].as_str().filter(|e| !e.is_empty()) {
            self.navigation_over(tab);
            if r["isDownload"] == true {
                return Ok(());
            }
            let elsewhere = self.state.lock().blocked_host.take();
            if let (Some(host), Some(a)) = (elsewhere, self.pinned()) {
                return Err(Error::new(
                    Code::OriginBlocked,
                    format!("the site redirected to {host}, which account {:?} does not cover", a.alias),
                )
                .hint(format!(
                    "if that is a sign-in page, the login may have expired: close this session, then ask the user to run `airlock account login {0}`. If the account needs that site, the user can add it with `airlock account sites {0}`",
                    a.alias
                )));
            }
            if err == "net::ERR_ABORTED" {
                // Downloads and 204 responses end this way. Say so either way.
                self.notice("the address did not open a page: it returned a file or nothing");
                return Ok(());
            }
            return Err(self.navigation_error(url.as_str(), err, mark));
        }
        self.wait_for_page(tab).await;
        Ok(())
    }

    fn navigation_error(&self, url: &str, err: &str, mark: u64) -> Error {
        // The refused host may be one the site redirected to.
        let refused = self
            .egress
            .denied_since(mark)
            .or_else(|| self.blocked_reason(url));
        if let Some((host, why)) = refused {
            let e = Error::new(
                Code::OriginBlocked,
                format!("{host} is blocked: {}", why.reason()),
            );
            return match why {
                Denial::PrivateNetwork => {
                    e.hint("the user can allow internal hosts in the Airlock settings")
                }
                _ => e,
            };
        }
        let e = Error::new(
            Code::NavigationFailed,
            format!("{}: {err}", self.url(url, 500)),
        );
        match err {
            "net::ERR_TUNNEL_CONNECTION_FAILED" | "net::ERR_NAME_NOT_RESOLVED" => {
                e.hint("the host does not exist or cannot be reached; check the spelling")
            }
            _ => e,
        }
    }

    async fn need_ref(&self, tab: u32, s: &Step) -> Result<FrameRef> {
        let r = s
            .target
            .as_deref()
            .ok_or_else(|| Error::bad(format!("{} needs ref", s.action)))?;
        self.resolve_ref(tab, r).await
    }

    pub(crate) async fn on_element(
        &self,
        tab: u32,
        s: &Step,
        r: &FrameRef,
        call: &str,
    ) -> Result<Value> {
        let v = self.page_call(tab, &r.frame, call).await?;
        if v["err"].is_null() {
            return Ok(v);
        }
        let target = s.target.as_deref().unwrap_or_default();
        Err(self
            .page_error(v.clone(), target)
            .await
            .unwrap_or_else(|| Error::new(Code::Internal, "the page gave no reason")))
    }

    /// What the page says went wrong. It is shortened there, and half a secret could not be
    /// told from other text any more, so they are taken out first.
    pub(crate) async fn page_error(&self, mut v: Value, r: &str) -> Option<Error> {
        v["err"].as_str()?;
        if self.account.get().is_some() {
            self.refresh_secrets().await;
            each_text(&mut v, &|s| self.scrub(s));
        }
        page_error(&v, r)
    }

    /// Scrolls the element into view and returns a point on it that is not
    /// covered by anything else, in main viewport coordinates, and the element's facts.
    async fn locate(&self, tab: u32, s: &Step, r: &FrameRef) -> Result<(f64, f64, Value)> {
        let _t = timed("locate");
        let main = self.with_tab(tab, |t| t.main_frame.clone())?;
        if r.frame != main {
            self.reveal_frame(tab, &r.frame).await?;
        }
        let mut v = self
            .on_element(tab, s, r, &format!("point({})", r.n))
            .await?;
        if s.action == "click" && v["facts"]["tag"] == "select" {
            return Err(Error::bad("use the select action for dropdowns"));
        }
        if v["facts"]["type"] == "file" {
            return Err(Error::bad("use the upload action for file fields"));
        }
        let facts = v["facts"].take();
        let c = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
        let (mut x, mut y) = (c(&v, "x"), c(&v, "y"));
        // The element's own document cannot see what covers its frame, so check
        // at every level that the click would really go down into it.
        let hop = format!(
            "function (x, y) {{ return {}.hop(this, x, y); }}",
            self.library()
        );
        let mut frame = r.frame.clone();
        while let Some((parent, mut v)) = self.on_frame_owner(tab, &frame, &hop, &[x, y]).await? {
            if v.get("err").is_some() {
                v["facts"] = json!({ "role": "element" });
            }
            let target = s.target.as_deref().unwrap_or_default();
            if let Some(e) = self.page_error(v.clone(), target).await {
                return Err(e);
            }
            (x, y) = (c(&v, "x"), c(&v, "y"));
            frame = parent;
        }
        Ok((x, y, facts))
    }

    /// Moves the pointer, then presses and releases `clicks` times. Everything is
    /// sent at once, so being cancelled cannot leave the button held down.
    async fn mouse(&self, tab: u32, x: f64, y: f64, clicks: u32) -> Result<()> {
        let sid = self.tab_sid(tab)?;
        let mut events = vec![json!({ "type": "mouseMoved", "x": x, "y": y })];
        for n in 1..=clicks {
            for (kind, held) in [("mousePressed", 1), ("mouseReleased", 0)] {
                events.push(json!({
                    "type": kind, "x": x, "y": y,
                    "button": "left", "buttons": held, "clickCount": n,
                }));
            }
        }
        self.watch(tab, false);
        self.input(tab, &sid, "Input.dispatchMouseEvent", events)
            .await
    }

    /// Sends input events and waits until the page has handled them.
    async fn input(&self, tab: u32, sid: &str, method: &str, events: Vec<Value>) -> Result<()> {
        let _t = timed("input");
        // The user may have taken over in the middle of a step. What is pressed is let go.
        let lets_go = |e: &Value| matches!(e["type"].as_str(), Some("mouseReleased" | "keyUp"));
        if !events.iter().all(lets_go) {
            self.agents_turn()?;
        }
        let limit = Duration::from_secs(5);
        let calls: Vec<_> = events
            .into_iter()
            .map(|e| self.cdp.call_with_timeout(Some(sid), method, e, limit))
            .collect();
        for c in calls {
            let done = tokio::select! {
                r = c => r,
                // It is acknowledged only when the dialog it opened is closed.
                () = self.dialog_asks(tab) => return Ok(()),
            };
            match done {
                Ok(_) => {}
                // The page navigated or closed before acknowledging.
                Err(e) if e.is_context_lost() => return Ok(()),
                Err(airlock_cdp::CdpError::Timeout(_)) => return Err(self.unresponsive(tab)),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    pub(crate) async fn click(self: &Arc<Self>, tab: u32, s: &Step, r: &FrameRef) -> Result<()> {
        let (mut x, mut y, facts) = self.locate(tab, s, r).await?;
        if let Some(kind) = self.sensitive(&facts, false) {
            let at = Some((x, y));
            self.agree(tab, "Click", &r.frame, r.n, kind, at).await?;
            // It may have moved meanwhile.
            (x, y, _) = self.locate(tab, s, r).await?;
        }
        self.mouse(tab, x, y, if s.double { 2 } else { 1 }).await
    }

    async fn describe(&self, tab: u32, target: &str, max: usize) -> Result<String> {
        let r = self.resolve_ref(tab, target).await?;
        let mut v = self
            .page_call(tab, &r.frame, &format!("detail({})", r.n))
            .await?;
        if let Some(e) = self.page_error(v.clone(), target).await {
            return Err(e);
        }
        if let Some(h) = v["href"].as_str() {
            v["href"] = self.url(h, 500).into();
        }
        let mut out = String::new();
        for (k, v) in v
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, v)| !v.is_null())
        {
            let v = self.scrub(v.as_str().map_or_else(|| v.to_string(), str::to_string));
            let _ = writeln!(out, "{k}: {}", clip(&v, max));
        }
        Ok(untrusted(&out))
    }

    /// Masks secret fields in every frame until the guard is dropped.
    async fn mask_secrets(self: &Arc<Self>, tab: u32) -> Result<impl Drop + use<>> {
        struct Unmask(Arc<Session>, u32, Vec<String>);
        impl Drop for Unmask {
            fn drop(&mut self) {
                let (s, tab, frames) = (self.0.clone(), self.1, std::mem::take(&mut self.2));
                tokio::spawn(async move {
                    for f in frames {
                        let _ = s.page_call(tab, &f, "unmask()").await;
                    }
                });
            }
        }
        let frames: Vec<String> = self.with_tab(tab, |t| t.frames.keys().cloned().collect())?;
        self.refresh_secrets().await;
        let prefixes = match self.account.get() {
            Some(b) => b.secret_prefixes(),
            None => json!([]),
        };
        let guard = Unmask(self.clone(), tab, frames);
        for f in &guard.2 {
            self.page_call(tab, f, &format!("mask({prefixes})")).await?;
        }
        Ok(guard)
    }

    /// Keys act on whatever has the focus, so that is what has to be judged.
    async fn check_press(self: &Arc<Self>, tab: u32, chord: &Chord) -> Result<()> {
        let (enter, space) = (chord.is("Enter"), chord.is(" "));
        if self.interactive || !(chord.types_text() || enter || space) {
            return Ok(());
        }
        // All frames: the focus may not be where it was asked to go.
        let frames: Vec<String> = self.with_tab(tab, |t| t.frames.keys().cloned().collect())?;
        for f in frames {
            if chord.types_text() {
                self.refuse_password(tab, &f, "activeFacts()").await?;
            }
            if !enter && !space {
                continue;
            }
            let v = self.page_call(tab, &f, "activeFacts()").await?;
            let facts = &v["facts"];
            if !facts.is_object() {
                continue;
            }
            let presses = !(enter && facts["enters"] == true)
                && (facts["submits"] == true
                    || matches!(facts["tag"].as_str(), Some("button" | "a" | "summary"))
                    || matches!(facts["role"].as_str(), Some(r) if r != "textbox" && r != "combobox" && r != "searchbox"));
            // Shift+Enter is a new line, and so is Enter while writing a form's text.
            let newline = facts["multiline"] == true
                && (chord.shift() || facts["form"].is_object() && !chord.command());
            if space && !presses || newline {
                continue;
            }
            if let Some(kind) = self.sensitive(facts, enter && !presses) {
                let action = if enter { "Press Enter" } else { "Press Space" };
                self.agree(tab, action, &f, 0, kind, None).await?;
            }
        }
        Ok(())
    }

    async fn type_text(self: &Arc<Self>, tab: u32, s: &Step, r: &FrameRef) -> Result<()> {
        let text = s
            .text
            .as_deref()
            .ok_or_else(|| Error::bad("type needs text"))?;
        let f = self
            .on_element(tab, s, r, &format!("focusField({}, {})", r.n, !s.append))
            .await?;
        let lines = f["facts"]["multiline"] == true;
        if f["direct"] == true {
            self.on_element(tab, s, r, &format!("setValue({}, {})", r.n, json!(text)))
                .await?;
        } else if text.is_empty() {
            if f["empty"] != true {
                self.press(tab, &r.sid, &Chord::parse("Delete")?).await?;
            }
        } else {
            if s.append && f["needsEnd"] == true {
                self.press(tab, &r.sid, &Chord::parse("End")?).await?;
            }
            if s.slowly {
                if f["empty"] != true && !s.append {
                    self.press(tab, &r.sid, &Chord::parse("Delete")?).await?;
                }
                self.type_keys(tab, &r.sid, text, lines).await?;
            } else {
                self.watch(tab, false);
                let ev = vec![json!({ "text": text })];
                self.input(tab, &r.sid, "Input.insertText", ev).await?;
            }
            // Some widgets only listen to real key presses.
            let check = format!("checkTyped({}, {})", r.n, json!(text));
            let v = self.page_call(tab, &r.frame, &check).await?;
            if v["empty"] == true {
                self.type_keys(tab, &r.sid, text, lines).await?;
            } else if v["matches"] == false && !s.append {
                self.notice("the field reformatted or limited the text; check its value");
            }
        }
        if s.submit {
            // Typing may have moved the focus.
            let enter = Chord::parse("Enter")?;
            self.check_press(tab, &enter).await?;
            self.press(tab, &r.sid, &enter).await?;
        }
        Ok(())
    }

    pub(crate) async fn press(&self, tab: u32, sid: &str, chord: &Chord) -> Result<()> {
        self.watch(tab, false);
        self.input(tab, sid, "Input.dispatchKeyEvent", chord.events().to_vec())
            .await
    }

    /// Types `text` key by key. `lines` says that the field takes line breaks; in any
    /// other they would submit the form, and a tab would go somewhere else.
    async fn type_keys(
        self: &Arc<Self>,
        tab: u32,
        sid: &str,
        text: &str,
        lines: bool,
    ) -> Result<()> {
        for c in text.chars() {
            let key = match c {
                // In a chat, Enter would send what is only being written.
                '\n' if lines => Chord::parse("Shift+Enter").ok(),
                c if c.is_control() => None,
                c => Chord::for_char(c),
            };
            if let Some(key) = key {
                if matches!(c, ' ' | '\n') {
                    // The page may have moved the focus to a button.
                    self.check_press(tab, &key).await?;
                }
                self.press(tab, sid, &key).await?;
            }
        }
        Ok(())
    }

    async fn wait(&self, tab: u32, s: &Step) -> Result<()> {
        let Some(text) = &s.text else {
            let ms = s.ms.unwrap_or(1000);
            tokio::time::sleep(Duration::from_millis(ms).min(MAX_WAIT)).await;
            self.settle(tab, None, ACTION_CAP).await;
            return Ok(());
        };
        let limit = Duration::from_millis(s.ms.unwrap_or(10_000)).min(MAX_WAIT);
        let start = std::time::Instant::now();
        let guarded = self.account.get().is_some();
        let ask = if guarded { "textAround" } else { "hasText" };
        let call = format!("{ask}({})", json!(text));
        loop {
            let frames: Vec<String> = self.with_tab(tab, |t| t.frames.keys().cloned().collect())?;
            let mut found = false;
            for f in frames {
                // The marks of cuts are still needed to tell what is hidden.
                let ask = self.page_call_raw(tab, &f, &call);
                let Ok(Ok(v)) = tokio::time::timeout(Duration::from_secs(2), ask).await else {
                    continue;
                };
                found |= if guarded {
                    self.shows(&v).await
                } else {
                    v == true
                };
            }
            if found != s.gone {
                self.settle(tab, None, ACTION_CAP).await;
                return Ok(());
            }
            if start.elapsed() > limit {
                return Err(Error::new(
                    Code::Timeout,
                    format!(
                        "{text:?} did not {} within {} ms",
                        if s.gone { "disappear" } else { "appear" },
                        limit.as_millis()
                    ),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Whether text the page was searched for is there for the agent to see.
    async fn shows(&self, found: &Value) -> bool {
        let hits = found.as_array().map(Vec::as_slice).unwrap_or_default();
        let Some(b) = self.account.get().filter(|_| !hits.is_empty()) else {
            return false;
        };
        self.refresh_secrets().await;
        hits.iter()
            .any(|h| b.shows([0, 1, 2].map(|i| h[i].as_str().unwrap_or_default())))
    }

    /// Signing in is the user's part: an agent that types a password could swap the
    /// stored login for somebody else's.
    async fn refuse_password(&self, tab: u32, frame: &str, call: &str) -> Result<()> {
        let Some(a) = self.pinned() else {
            return Ok(());
        };
        let v = self.page_call(tab, frame, call).await?;
        if v["facts"]["password"] != true {
            return Ok(());
        }
        Err(Error::new(
            Code::UserOnly,
            "passwords are not typed in a session of a stored account",
        )
        .hint(format!(
            "if the site asks to sign in, use the action sign_in, which enters what the user stored for {}. For anything else, or without a stored login, use ask_user so that the user types it",
            a.alias
        )))
    }

    pub fn summary(&self) -> String {
        let st = self.state.lock();
        let mut s = self.id.clone();
        if let Some(b) = self.account.get() {
            let _ = write!(s, " account={}", b.account().alias);
        }
        if !st.goal.is_empty() {
            let _ = write!(s, " goal={:?}", clip(&st.goal, 80));
        }
        for (id, t) in &st.tabs {
            let mark = if *id == st.home() { "*" } else { "" };
            let _ = write!(s, "\n  t{id}{mark} {}", self.url(&t.url, 200));
        }
        s
    }
}

fn parse_tab(s: &Step) -> Result<u32> {
    let needed = || Error::bad(format!("{} needs tab, like \"t2\"", s.action));
    tab_id(s.tab.as_deref().ok_or_else(needed)?)
}

pub(crate) fn tab_id(t: &str) -> Result<u32> {
    let id = t.trim().trim_start_matches('t').parse().ok();
    id.filter(|id| *id > 0)
        .ok_or_else(|| Error::bad("tab is not one like \"t2\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_urls_are_accepted() {
        assert_eq!(
            parse_web_url("example.com/a").unwrap().as_str(),
            "https://example.com/a"
        );
        assert_eq!(
            parse_web_url("localhost:3000/x").unwrap().as_str(),
            "https://localhost:3000/x"
        );
        assert!(parse_web_url("http://a.b").is_ok());
        for bad in [
            "file:///c:/windows/win.ini",
            "javascript:alert(1)",
            "javascript:80",
            "about:blank",
            "data:text/html,hi",
            "chrome://settings",
            "view-source:https://a.b",
            "https://user:pw@a.b/",
            "",
        ] {
            assert!(parse_web_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn untrusted_blocks_use_a_fresh_nonce() {
        assert_ne!(untrusted("x"), untrusted("x"));
    }
}
