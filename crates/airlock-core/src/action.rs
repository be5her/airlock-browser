//! What an agent can do to a page, and what it is told afterwards.

use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::egress::Denial;
use crate::error::{Code, Error, Result};
use crate::keys::Chord;
use crate::network::{select, shape};
use crate::session::{DialogAnswer, FrameRef, Session, strip_query};
use crate::snapshot::{DEFAULT_MAX_CHARS, clip};

const ACTION_CAP: Duration = Duration::from_secs(5);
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
    pub dialog: Option<String>,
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
    #[serde(default)]
    pub mode: ObserveMode,
    pub find: Option<String>,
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
fn untrusted(body: &str) -> String {
    let nonce: u32 = rand::random();
    format!("<page untrusted=\"true\" id=\"{nonce:08x}\">\n{body}</page id=\"{nonce:08x}\">\n")
}

fn page_error(v: &Value, r: &str) -> Option<Error> {
    let code = Code::from_page(v["err"].as_str()?);
    let name = v["facts"]["name"].as_str().unwrap_or_default();
    let role = v["facts"]["role"].as_str().unwrap_or("element");
    let what = if name.is_empty() {
        format!("{r} ({role})")
    } else {
        format!("{r} ({role} {:?})", clip(name, 60))
    };
    let e = match code {
        Code::StaleRef => Error::new(code, format!("{r} is no longer on the page"))
            .hint("use refs from the latest page content"),
        Code::ElementDisabled => Error::new(code, format!("{what} is disabled"))
            .hint("something else on the page probably has to be filled in first"),
        Code::ElementObscured => Error::new(
            code,
            format!(
                "{what} is covered by {}",
                v["by"].as_str().unwrap_or("another element")
            ),
        )
        .hint("dismiss or close the covering element first"),
        Code::ElementNotVisible => Error::new(code, format!("{what} is not visible")),
        Code::OptionNotFound => Error::new(
            code,
            format!("no such option in {r}; available: {}", v["options"]),
        ),
        Code::InvalidValue => Error::new(code, format!("{what} rejected the value")).hint(
            "date inputs take YYYY-MM-DD, time HH:MM, month YYYY-MM, week YYYY-Www, color #rrggbb",
        ),
        _ => Error::new(code, format!("{what}: {code}")),
    };
    Some(e)
}

/// Only web pages: never `file:`, `chrome:`, `data:` or `javascript:`.
pub(crate) fn parse_web_url(raw: &str) -> Result<url::Url> {
    let raw = raw.trim();
    let parsed = match url::Url::parse(raw) {
        Ok(u) if u.cannot_be_a_base() || u.host_str().is_none() && u.scheme() != "file" => {
            // `localhost:3000/x` parses as scheme "localhost".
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

impl Session {
    /// Runs steps in order, stopping at the first failure, then reports what
    /// changed on the page.
    pub async fn act(
        self: &Arc<Self>,
        steps: &[Step],
        max_chars: Option<usize>,
    ) -> Result<ActOutcome> {
        if steps.is_empty() || steps.len() > MAX_STEPS {
            return Err(Error::bad(format!("give between 1 and {MAX_STEPS} steps")));
        }
        let mut seen = self.op.lock().await;
        self.state.lock().last_used = std::time::Instant::now();
        let before = {
            let st = self.state.lock();
            (
                st.active,
                st.tabs
                    .get(&st.active)
                    .map(|t| (t.navigations, t.url.clone())),
            )
        };

        let mut error = None;
        let mut done = 0;
        for step in steps {
            self.state.lock().dialog = match step.dialog.as_deref() {
                Some("accept") => DialogAnswer::Accept(step.text.clone()),
                _ => DialogAnswer::Dismiss,
            };
            match self.step(step).await {
                Ok(()) => done += 1,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        self.state.lock().dialog = DialogAnswer::Dismiss;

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
        match self.report(&mut seen, before, max_chars).await {
            Ok(page) => text.push_str(&page),
            Err(e) => {
                let _ = writeln!(text, "page unavailable: {e}");
                error.get_or_insert(e);
            }
        }
        self.state.lock().last_used = std::time::Instant::now();
        Ok(ActOutcome { text, error })
    }

    async fn report(
        &self,
        seen: &mut std::collections::HashMap<u32, crate::snapshot::PageView>,
        before: (u32, Option<(u64, String)>),
        max_chars: Option<usize>,
    ) -> Result<String> {
        let max = max_chars.unwrap_or(DEFAULT_MAX_CHARS).clamp(200, 200_000);
        let tab = self.active_tab()?;
        let view = self.read_page(tab).await?;
        let (navs, status) = self.with_tab(tab, |t| (t.navigations, t.status))?;
        let mut body = String::new();
        let moved = tab != before.0 || before.1.as_ref().is_none_or(|(n, _)| *n != navs);
        if moved {
            let _ = write!(body, "now on t{tab}");
            if let Some(s) = status {
                let _ = write!(body, " (HTTP {s})");
            }
            body.push('\n');
        }
        for n in self.take_notices() {
            let _ = writeln!(body, "notice: {n}");
        }
        body.push_str(&view.header());
        let diff = (!moved)
            .then(|| seen.get(&tab).and_then(|old| view.diff_from(old, max)))
            .flatten();
        match diff {
            Some(d) => {
                body.push_str("changes since you last looked:\n");
                body.push_str(&d);
            }
            None => {
                body.push('\n');
                body.push_str(&view.full(0, max));
            }
        }
        seen.insert(tab, view);
        Ok(untrusted(&body))
    }

    pub async fn observe(self: &Arc<Self>, o: &ObserveOptions) -> Result<Observation> {
        let max = o.max_chars.unwrap_or(DEFAULT_MAX_CHARS).clamp(200, 200_000);
        let mut seen = self.op.lock().await;
        let tab = self.active_tab()?;
        match o.mode {
            ObserveMode::Network => self.observe_network(o, max).map(Observation::Text),
            ObserveMode::Screenshot => {
                let sid = self.tab_sid(tab)?;
                let r = self
                    .cdp
                    .call(
                        Some(&sid),
                        "Page.captureScreenshot",
                        json!({ "format": "jpeg", "quality": 60, "optimizeForSpeed": true }),
                    )
                    .await?;
                Ok(Observation::Image {
                    data: r["data"].as_str().unwrap_or_default().to_string(),
                    mime: "image/jpeg",
                })
            }
            ObserveMode::Page | ObserveMode::Diff => {
                let view = self.read_page(tab).await?;
                let mut body = String::new();
                for n in self.take_notices() {
                    let _ = writeln!(body, "notice: {n}");
                }
                body.push_str(&view.header());
                let diff = (o.mode == ObserveMode::Diff)
                    .then(|| seen.get(&tab).and_then(|old| view.diff_from(old, max)))
                    .flatten();
                body.push('\n');
                body.push_str(&match (&o.find, diff) {
                    (Some(q), _) => view.find(q, max),
                    (None, Some(d)) => d,
                    (None, None) => view.full(o.offset, max),
                });
                seen.insert(tab, view);
                Ok(Observation::Text(untrusted(&body)))
            }
        }
    }

    fn observe_network(&self, o: &ObserveOptions, max: usize) -> Result<String> {
        let st = self.state.lock();
        let Some(id) = o.id else {
            let find = o.find.as_deref().unwrap_or_default().to_lowercase();
            let mut out = String::new();
            for e in st
                .net
                .list()
                .rev()
                .filter(|e| e.url.to_lowercase().contains(&find))
                .take(40)
            {
                let what = match &e.body {
                    Some(b) => serde_json::from_str::<Value>(b)
                        .map(|v| shape(&v))
                        .unwrap_or_else(|_| "not valid JSON".into()),
                    None => "body not kept".into(),
                };
                let _ = writeln!(
                    out,
                    "id={} t{} {} {} {} ({} bytes) {}",
                    e.id,
                    e.tab,
                    e.method,
                    e.status,
                    strip_query(&e.url),
                    e.size,
                    clip(&what, 300)
                );
            }
            if out.is_empty() {
                return Ok("no JSON responses captured yet\n".into());
            }
            return Ok(untrusted(&out));
        };
        let e = st
            .net
            .get(id)
            .ok_or_else(|| Error::bad(format!("no captured response with id {id}")))?;
        let body = e
            .body
            .clone()
            .ok_or_else(|| Error::bad("that response was too large to keep"))?;
        drop(st);
        let v: Value = serde_json::from_str(&body)
            .map_err(|_| Error::bad("that response is not valid JSON"))?;
        let v = match o.path.as_deref() {
            Some(p) => select(&v, p).ok_or_else(|| Error::bad(format!("nothing at path {p:?}")))?,
            None => v,
        };
        let s = v.to_string();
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

    async fn step(self: &Arc<Self>, s: &Step) -> Result<()> {
        // Navigation is how one recovers from a crashed or missing tab.
        if s.action == "navigate" {
            return self.navigate(s).await;
        }
        let tab = self.active_tab()?;
        match s.action.as_str() {
            "click" => {
                let r = self.need_ref(tab, s).await?;
                self.click(tab, s, &r).await?;
            }
            "hover" => {
                let r = self.need_ref(tab, s).await?;
                let (x, y) = self.locate(tab, s, &r).await?;
                self.mouse(tab, "mouseMoved", x, y, 0).await?;
            }
            "type" => {
                let r = self.need_ref(tab, s).await?;
                self.type_text(tab, s, &r).await?;
            }
            "select" => {
                let r = self.need_ref(tab, s).await?;
                let wanted = match (&s.values, &s.text) {
                    (Some(v), _) if !v.is_empty() => v.clone(),
                    (_, Some(t)) => vec![t.clone()],
                    _ => return Err(Error::bad("select needs values")),
                };
                self.on_element(
                    tab,
                    s,
                    &r,
                    &format!("selectOption({}, {})", r.n, json!(wanted)),
                )
                .await?;
            }
            "check" => {
                let r = self.need_ref(tab, s).await?;
                let want = s.checked.unwrap_or(true);
                let call = format!("checkedState({})", r.n);
                if self.on_element(tab, s, &r, &call).await?["checked"] != want {
                    self.click(tab, s, &r).await?;
                    self.settle(tab, ACTION_CAP).await;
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
                        if let Some(e) = page_error(&v, s.target.as_deref().unwrap_or_default()) {
                            return Err(e);
                        }
                        r.sid
                    }
                    None => self.tab_sid(tab)?,
                };
                self.press(&sid, &chord).await?;
            }
            "scroll" => {
                let dir = s.direction.as_deref().unwrap_or("down");
                if !matches!(dir, "up" | "down" | "top" | "bottom" | "to") {
                    return Err(Error::bad("direction must be up, down, top, bottom or to"));
                }
                let pages = s.pages.unwrap_or(1.0).clamp(0.1, 20.0);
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
                if let Some(e) = page_error(&v, s.target.as_deref().unwrap_or("the page")) {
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
                let h = self
                    .cdp
                    .call(Some(&sid), "Page.getNavigationHistory", json!({}))
                    .await?;
                let i = h["currentIndex"].as_i64().unwrap_or(0)
                    + if s.action == "back" { -1 } else { 1 };
                let entry = usize::try_from(i).ok().and_then(|i| h["entries"].get(i));
                let Some(entry) = entry.filter(|e| e["url"] != "about:blank") else {
                    return Err(Error::bad(format!("no page to go {} to", s.action)));
                };
                self.cdp
                    .call(
                        Some(&sid),
                        "Page.navigateToHistoryEntry",
                        json!({ "entryId": entry["id"] }),
                    )
                    .await?;
                self.settle(tab, NAV_CAP).await;
                return Ok(());
            }
            "reload" => {
                let sid = self.tab_sid(tab)?;
                self.mark_loading(tab)?;
                self.cdp.call(Some(&sid), "Page.reload", json!({})).await?;
                self.settle(tab, NAV_CAP).await;
                return Ok(());
            }
            "wait" => return self.wait(tab, s).await,
            "switch_tab" => {
                let id = parse_tab(s)?;
                let mut st = self.state.lock();
                if !st.tabs.contains_key(&id) {
                    return Err(Error::new(Code::TabNotFound, format!("no tab t{id}")));
                }
                st.active = id;
                return Ok(());
            }
            "close_tab" => {
                let id = if s.tab.is_some() { parse_tab(s)? } else { tab };
                let target = self.with_tab(id, |t| t.target_id.clone())?;
                self.cdp
                    .call(None, "Target.closeTarget", json!({ "targetId": target }))
                    .await?;
                let gone = || !self.state.lock().tabs.contains_key(&id);
                for _ in 0..100 {
                    if gone() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                return Ok(());
            }
            other => {
                return Err(Error::bad(format!("unknown action {other:?}")).hint(
                    "actions: navigate click type select check press hover scroll wait back forward reload switch_tab close_tab",
                ));
            }
        }
        self.after_action(tab).await;
        Ok(())
    }

    /// Settles the tab that was acted on, then any tab it opened.
    async fn after_action(&self, tab: u32) {
        let settled = self.settle(tab, ACTION_CAP).await;
        // A navigation deserves more patience than an in-page update.
        let navigating = self.with_tab(tab, |t| !t.dom_ready).unwrap_or(false);
        if settled.timed_out && navigating && self.settle(tab, NAV_CAP).await.timed_out {
            self.notice("the page is still loading");
        }
        let active = self.state.lock().active;
        if active != tab && active != 0 {
            self.settle(active, NAV_CAP).await;
        }
    }

    fn mark_loading(&self, tab: u32) -> Result<()> {
        self.with_tab(tab, |t| {
            t.loading = true;
            t.dom_ready = false;
            t.status = None;
        })
    }

    async fn navigate(self: &Arc<Self>, s: &Step) -> Result<()> {
        let url = parse_web_url(
            s.url
                .as_deref()
                .ok_or_else(|| Error::bad("navigate needs url"))?,
        )?;
        let tab = match self.active_tab() {
            Ok(t) => t,
            Err(e) if matches!(e.code, Code::TabNotFound | Code::PageCrashed) => {
                self.new_tab().await?
            }
            Err(e) => return Err(e),
        };
        self.navigate_tab(tab, &url).await
    }

    async fn navigate_tab(&self, tab: u32, url: &url::Url) -> Result<()> {
        let sid = self.tab_sid(tab)?;
        self.with_tab(tab, |t| t.status = None)?;
        let r = self
            .cdp
            .call(
                Some(&sid),
                "Page.navigate",
                json!({ "url": url.as_str(), "transitionType": "typed" }),
            )
            .await?;
        if let Some(err) = r["errorText"].as_str().filter(|e| !e.is_empty()) {
            if r["isDownload"] == true || err == "net::ERR_ABORTED" {
                // The server answered with a file or an empty response.
                tokio::time::sleep(Duration::from_millis(150)).await;
                return Ok(());
            }
            return Err(self.navigation_error(url.as_str(), err));
        }
        if self.settle(tab, NAV_CAP).await.timed_out {
            self.notice("the page is still loading");
        }
        Ok(())
    }

    fn navigation_error(&self, url: &str, err: &str) -> Error {
        if let Some((host, why)) = self.blocked_reason(url) {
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
            format!("{}: {err}", strip_query(url)),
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

    async fn on_element(&self, tab: u32, s: &Step, r: &FrameRef, call: &str) -> Result<Value> {
        let v = self.page_call(tab, &r.frame, call).await?;
        match page_error(&v, s.target.as_deref().unwrap_or_default()) {
            Some(e) => Err(e),
            None => Ok(v),
        }
    }

    /// Scrolls the element into view and returns a point on it that is not
    /// covered by anything else, in main viewport coordinates.
    async fn locate(&self, tab: u32, s: &Step, r: &FrameRef) -> Result<(f64, f64)> {
        let main = self.with_tab(tab, |t| t.main_frame.clone())?;
        if r.frame != main {
            self.scroll_frame_into_view(tab, &r.frame).await?;
        }
        let v = self
            .on_element(tab, s, r, &format!("point({})", r.n))
            .await?;
        if s.action == "click" && v["facts"]["tag"] == "select" {
            return Err(Error::bad("use the select action for dropdowns"));
        }
        if v["facts"]["type"] == "file" {
            return Err(Error::bad("file uploads are not available"));
        }
        let (dx, dy) = self.frame_offset(tab, &r.frame).await?;
        let c = |k: &str| v[k].as_f64().unwrap_or(0.0);
        Ok((c("x") + dx, c("y") + dy))
    }

    async fn scroll_frame_into_view(&self, tab: u32, frame: &str) -> Result<()> {
        let parent = self.with_tab(tab, |t| {
            let p = t.frames.get(frame)?.parent.clone()?;
            Some(t.frames.get(&p)?.sid.clone())
        })?;
        if let Some(sid) = parent {
            let o = self
                .cdp
                .call(Some(&sid), "DOM.getFrameOwner", json!({ "frameId": frame }))
                .await?;
            let _ = self
                .cdp
                .call(
                    Some(&sid),
                    "DOM.scrollIntoViewIfNeeded",
                    json!({ "backendNodeId": o["backendNodeId"] }),
                )
                .await;
        }
        Ok(())
    }

    async fn mouse(&self, tab: u32, kind: &str, x: f64, y: f64, clicks: u32) -> Result<()> {
        let sid = self.tab_sid(tab)?;
        let mut p = json!({ "type": kind, "x": x, "y": y });
        if clicks > 0 {
            p["button"] = "left".into();
            p["clickCount"] = clicks.into();
            p["buttons"] = u32::from(kind == "mousePressed").into();
        }
        match self
            .cdp
            .call_with_timeout(
                Some(&sid),
                "Input.dispatchMouseEvent",
                p,
                Duration::from_secs(8),
            )
            .await
        {
            Ok(_) => Ok(()),
            // The click navigated or closed its own page before acknowledging.
            Err(e) if e.is_context_lost() => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    async fn click(&self, tab: u32, s: &Step, r: &FrameRef) -> Result<()> {
        let (x, y) = self.locate(tab, s, r).await?;
        self.mouse(tab, "mouseMoved", x, y, 0).await?;
        for n in 1..=if s.double { 2 } else { 1 } {
            self.mouse(tab, "mousePressed", x, y, n).await?;
            if self.tab_sid(tab).is_err() {
                return Ok(());
            }
            self.mouse(tab, "mouseReleased", x, y, n).await?;
        }
        Ok(())
    }

    async fn type_text(&self, tab: u32, s: &Step, r: &FrameRef) -> Result<()> {
        let text = s
            .text
            .as_deref()
            .ok_or_else(|| Error::bad("type needs text"))?;
        let f = self
            .on_element(tab, s, r, &format!("focusField({}, {})", r.n, !s.append))
            .await?;
        if f["direct"] == true {
            self.on_element(tab, s, r, &format!("setValue({}, {})", r.n, json!(text)))
                .await?;
        } else if text.is_empty() {
            if f["empty"] != true {
                self.press(&r.sid, &Chord::parse("Delete")?).await?;
            }
        } else {
            self.cdp
                .call(Some(&r.sid), "Input.insertText", json!({ "text": text }))
                .await?;
            // Some widgets only listen to real key presses.
            let check = format!("checkTyped({}, {})", r.n, json!(text));
            let v = self.page_call(tab, &r.frame, &check).await?;
            if v["empty"] == true {
                for c in text.chars() {
                    let key = match c {
                        '\n' => Chord::parse("Enter")?,
                        c => Chord::parse(&c.to_string())?,
                    };
                    self.press(&r.sid, &key).await?;
                }
            } else if v["matches"] == false && !s.append {
                self.notice("the field reformatted or limited the text; check its value");
            }
        }
        if s.submit {
            self.press(&r.sid, &Chord::parse("Enter")?).await?;
        }
        Ok(())
    }

    async fn press(&self, sid: &str, chord: &Chord) -> Result<()> {
        for ev in chord.events() {
            match self
                .cdp
                .call_with_timeout(
                    Some(sid),
                    "Input.dispatchKeyEvent",
                    ev,
                    Duration::from_secs(8),
                )
                .await
            {
                Ok(_) => {}
                Err(e) if e.is_context_lost() => return Ok(()),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    async fn wait(&self, tab: u32, s: &Step) -> Result<()> {
        let Some(text) = &s.text else {
            let ms = s.ms.unwrap_or(1000);
            tokio::time::sleep(Duration::from_millis(ms).min(MAX_WAIT)).await;
            self.settle(tab, ACTION_CAP).await;
            return Ok(());
        };
        let limit = Duration::from_millis(s.ms.unwrap_or(10_000)).min(MAX_WAIT);
        let start = std::time::Instant::now();
        let call = format!("hasText({})", json!(text));
        loop {
            let frames: Vec<String> = self.with_tab(tab, |t| t.frames.keys().cloned().collect())?;
            for f in frames {
                if let Ok(Ok(v)) =
                    tokio::time::timeout(Duration::from_secs(2), self.page_call(tab, &f, &call))
                        .await
                    && v == true
                {
                    self.settle(tab, ACTION_CAP).await;
                    return Ok(());
                }
            }
            if start.elapsed() > limit {
                return Err(Error::new(
                    Code::Timeout,
                    format!("{text:?} did not appear within {} ms", limit.as_millis()),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub fn summary(&self) -> String {
        let st = self.state.lock();
        let mut s = self.id.clone();
        if !st.goal.is_empty() {
            let _ = write!(s, " goal={:?}", clip(&st.goal, 80));
        }
        for (id, t) in &st.tabs {
            let mark = if *id == st.active { "*" } else { "" };
            let _ = write!(s, "\n  t{id}{mark} {}", strip_query(&t.url));
        }
        s
    }
}

fn parse_tab(s: &Step) -> Result<u32> {
    s.tab
        .as_deref()
        .and_then(|t| t.trim().trim_start_matches('t').parse().ok())
        .ok_or_else(|| Error::bad(format!("{} needs tab, like \"t2\"", s.action)))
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
