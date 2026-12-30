//! What the user can do with a running session: look over the agent's shoulder, and
//! take the page over. It stays the same page, with everything typed and opened so
//! far; only who is steering changes.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::error::{Code, Error, Result};
use crate::history::Event;
use crate::redact;
use crate::session::{Session, push_notice};

/// A picture of the page.
#[derive(Debug, Clone, Serialize)]
pub struct Frame {
    /// JPEG, base64.
    pub data: String,
    /// Size of the page's viewport in its own units.
    pub width: f64,
    pub height: f64,
}

pub(crate) struct OpenDialog {
    pub kind: String,
    pub message: String,
    pub default: String,
    pub sid: Arc<str>,
}

/// What an agent finds that wants to do something.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pause {
    #[default]
    Off,
    /// Its next step waits, for as long as its call can.
    Hold,
    /// Its next step fails, so that it can hear what the user has to say.
    Refuse,
}

#[derive(Default)]
pub(crate) struct Control {
    pub pause: Pause,
    /// The user is steering. Agents have to wait.
    pub user: bool,
    /// The tab a running call had in use when the user took over. It goes on there.
    pub left: Option<u32>,
    /// The tab in which the user is asked to do something, until they have.
    pub asked: Option<u32>,
    /// The call that asked named no tab.
    pub asked_home: bool,
    pub dialog: Option<OpenDialog>,
    /// A file chooser that is open: CDP session and element.
    pub chooser: Option<(Arc<str>, Value)>,
    screen: Option<watch::Sender<Option<Arc<Frame>>>>,
    size: (f64, f64),
}

impl Control {
    pub fn frame(&mut self, p: &Value) {
        let m = &p["metadata"];
        let n = |k: &str| m[k].as_f64().unwrap_or(0.0);
        self.size = (n("deviceWidth"), n("deviceHeight"));
        if let Some(tx) = &self.screen {
            tx.send_replace(Some(Arc::new(Frame {
                data: p["data"].as_str().unwrap_or_default().to_string(),
                width: self.size.0,
                height: self.size.1,
            })));
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TabInfo {
    pub id: u32,
    pub url: String,
    pub active: bool,
}

/// A session as shown to the user.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    /// Milliseconds since 1970.
    pub started: u64,
    pub account: Option<String>,
    pub goal: String,
    /// It works on a copy of the account that cannot change anything.
    pub copy: bool,
    pub tabs: Vec<TabInfo>,
    /// The user is in control.
    pub user: bool,
    /// The agent is in the middle of a step.
    pub busy: bool,
    /// The user has told the agent to wait.
    pub paused: bool,
    /// The agent's name for itself.
    pub agent: Option<String>,
    /// The task it works on, if that was given in the app.
    pub task: Option<String>,
    /// How closely the agent is watched, if it is.
    pub guard: Option<airlock_vault::Guard>,
    pub idle_seconds: u64,
    /// Kind, message and suggested answer of an open dialog.
    pub dialog: Option<(String, String, String)>,
    pub wants_file: bool,
}

/// Something the user does in the page. Positions are fractions of its size.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum UserInput {
    #[serde(rename_all = "camelCase")]
    Mouse {
        /// `mousePressed`, `mouseReleased` or `mouseMoved`.
        event: String,
        x: f64,
        y: f64,
        button: String,
        buttons: u32,
        clicks: u32,
        modifiers: u32,
    },
    Wheel {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    },
    #[serde(rename_all = "camelCase")]
    Key {
        down: bool,
        key: String,
        code: String,
        key_code: u32,
        text: Option<String>,
        modifiers: u32,
    },
    Text {
        text: String,
    },
    Navigate {
        url: String,
    },
    Back,
    Forward,
    Reload,
    SwitchTab {
        tab: u32,
    },
    CloseTab {
        tab: u32,
    },
    Dialog {
        accept: bool,
        text: Option<String>,
    },
    Files {
        paths: Vec<PathBuf>,
    },
}

impl Session {
    pub fn info(&self) -> SessionInfo {
        let guard = self.guard();
        let st = self.state.lock();
        SessionInfo {
            id: self.id.clone(),
            started: st.started,
            account: self.account.get().map(|b| b.account().alias.clone()),
            goal: st.goal.clone(),
            copy: self.account.get().is_some_and(|b| b.snapshot),
            tabs: st
                .tabs
                .iter()
                .map(|(id, t)| TabInfo {
                    id: *id,
                    url: redact::url(&t.url),
                    active: *id == st.active,
                })
                .collect(),
            user: st.control.user,
            busy: st.acting,
            paused: st.control.pause != Pause::Off,
            agent: st.agent.clone(),
            task: st.task.clone(),
            guard,
            idle_seconds: st.last_used.elapsed().as_secs(),
            dialog: st
                .control
                .dialog
                .as_ref()
                .map(|d| (d.kind.clone(), d.message.clone(), d.default.clone())),
            wants_file: st.control.chooser.is_some(),
        }
    }

    /// The whole address of the page in use. Unlike all that agents are told, it may have
    /// secrets in it: it is only for opening the page again.
    pub fn place(&self) -> Option<String> {
        let st = self.state.lock();
        let t = st.tabs.get(&st.active)?;
        t.url.starts_with("http").then(|| t.url.clone())
    }

    /// Whether it still has a browser.
    pub fn is_open(&self) -> bool {
        !self.state.lock().closed && !self.has_ended()
    }

    /// Lets the agent's next step wait, or go on.
    pub fn set_pause(&self, pause: Pause) {
        let before = std::mem::replace(&mut self.state.lock().control.pause, pause);
        match (before, pause) {
            (Pause::Off, Pause::Off) => {}
            (Pause::Off, _) => self.log(Event::Paused),
            (_, Pause::Off) => self.log(Event::WentOn),
            _ => {}
        }
        self.told();
    }

    /// Waits until the agent may go on, for as long as its call can.
    pub(crate) async fn unpaused(&self) -> Result<()> {
        loop {
            let mut changed = std::pin::pin!(self.changed());
            changed.as_mut().enable();
            let (pause, left) = {
                let st = self.state.lock();
                (st.control.pause, st.consent.patience())
            };
            if pause == Pause::Off {
                return Ok(());
            }
            let waited = tokio::time::timeout(left, changed).await;
            if pause == Pause::Refuse || waited.is_err() {
                return Err(Error::new(Code::Paused, "the user has paused this session")
                    .hint("this step was not done; try it again later, or ask the user"));
            }
        }
    }

    /// Fails while the user is steering.
    pub(crate) fn agents_turn(&self) -> Result<()> {
        if !self.state.lock().control.user {
            return Ok(());
        }
        Err(
            Error::new(Code::UserInControl, "the user has taken over this session")
                .hint("wait until they give it back: use act with ask_user, or try again later"),
        )
    }

    /// Hands the page to the user. The agent's next step fails until it is given back.
    pub fn take_control(self: &Arc<Self>) -> Result<()> {
        self.active_tab()?;
        let (already, visual) = {
            let mut st = self.state.lock();
            if !st.control.user {
                st.control.left = st.calling.then_some(st.active);
                st.show_asked();
            }
            let already = std::mem::replace(&mut st.control.user, true);
            (already, st.visual)
        };
        let blind = !already && !visual;
        if !already {
            self.log(Event::TookOver);
        }
        if blind {
            // A person needs the pictures, for a captcha if for nothing else.
            self.update_resource_rules();
            let frames: Vec<_> = {
                let st = self.state.lock();
                let tab = st.tabs.get(&st.active);
                let frames = tab.into_iter().flat_map(|t| t.frames.keys().cloned());
                frames.map(|f| (st.active, f)).collect()
            };
            let this = self.clone();
            tokio::spawn(async move {
                let show = |(tab, f): (u32, String)| {
                    let this = this.clone();
                    async move {
                        let _ = this.page_eval(tab, &f, "__airlock.showImages()").await;
                    }
                };
                futures_util::future::join_all(frames.into_iter().map(show)).await;
            });
        }
        Ok(())
    }

    pub fn give_back(self: &Arc<Self>) {
        let open = {
            let mut st = self.state.lock();
            if !std::mem::take(&mut st.control.user) {
                return;
            }
            st.last_used = std::time::Instant::now();
            // Whoever hands the page back wants the agent to go on.
            st.control.pause = Pause::Off;
            st.control.chooser = None;
            st.resume();
            push_notice(
                &mut st,
                0,
                "the user was in control of this page and has given it back".into(),
                None,
            );
            st.control.dialog.take()
        };
        if let Some(d) = open {
            self.cdp.send(
                Some(&d.sid),
                "Page.handleJavaScriptDialog",
                json!({ "accept": false }),
            );
        }
        self.log(Event::GaveBack);
        self.told();
        self.update_resource_rules();
        self.save_account_soon();
    }

    /// Pictures of the active tab whenever it changes, for as long as anyone looks.
    pub fn screen(self: &Arc<Self>) -> watch::Receiver<Option<Arc<Frame>>> {
        let mut st = self.state.lock();
        if let Some(tx) = &st.control.screen {
            return tx.subscribe();
        }
        let (tx, rx) = watch::channel(None);
        st.control.screen = Some(tx);
        drop(st);
        let this = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut on: Option<Arc<str>> = None;
            loop {
                let Some(s) = this.upgrade() else { return };
                let (want, done) = {
                    let mut st = s.state.lock();
                    let watched = st.control.screen.as_ref().is_some_and(|t| !t.is_closed());
                    let done = st.closed || !watched;
                    if done {
                        st.control.screen = None;
                    }
                    let tab = st.tabs.get(&st.active).filter(|t| t.ready && !t.crashed);
                    (tab.map(|t| t.sid.clone()).filter(|_| !done), done)
                };
                if want != on {
                    if let Some(old) = &on {
                        s.cdp.send(Some(old), "Page.stopScreencast", json!({}));
                    }
                    if let Some(new) = &want {
                        s.cdp.send(Some(new), "Page.bringToFront", json!({}));
                        s.cdp.send(
                            Some(new),
                            "Page.startScreencast",
                            json!({ "format": "jpeg", "quality": 70, "maxWidth": 1600, "maxHeight": 1200 }),
                        );
                    }
                    on = want;
                }
                if done {
                    return;
                }
                drop(s);
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        });
        rx
    }

    /// Passes on what the user does. Only while they are in control.
    pub async fn user_input(self: &Arc<Self>, input: UserInput) -> Result<()> {
        let (tab, sid, (w, h)) = {
            let mut st = self.state.lock();
            if !st.control.user {
                return Err(Error::bad("take over the session first"));
            }
            st.last_used = std::time::Instant::now();
            let tab = st.active;
            let sid = st.tabs.get(&tab).map(|t| t.sid.clone());
            (tab, sid, st.control.size)
        };
        let need = || sid.clone().ok_or_else(|| Error::bad("no tab is open"));
        let limit = Duration::from_secs(5);
        let send = async |sid: &str, method: &str, p: Value| {
            match self
                .cdp
                .call_with_timeout(Some(sid), method, p, limit)
                .await
            {
                // The page navigated or closed under the event.
                Err(e) if !e.is_context_lost() => Err(Error::from(e)),
                _ => Ok(()),
            }
        };
        match input {
            UserInput::Mouse {
                event,
                x,
                y,
                button,
                buttons,
                clicks,
                modifiers,
            } => {
                let p = json!({
                    "type": event, "x": x * w, "y": y * h, "button": button,
                    "buttons": buttons, "clickCount": clicks, "modifiers": modifiers,
                });
                // A click may open a dialog, which answers only when it is closed.
                self.cdp.send(Some(&need()?), "Input.dispatchMouseEvent", p);
                Ok(())
            }
            UserInput::Wheel { x, y, dx, dy } => {
                let p = json!({ "type": "mouseWheel", "x": x * w, "y": y * h, "deltaX": dx, "deltaY": dy });
                self.cdp.send(Some(&need()?), "Input.dispatchMouseEvent", p);
                Ok(())
            }
            UserInput::Key {
                down,
                key,
                code,
                key_code,
                text,
                modifiers,
            } => {
                let kind = match (down, &text) {
                    (false, _) => "keyUp",
                    (true, Some(_)) => "keyDown",
                    (true, None) => "rawKeyDown",
                };
                let mut p = json!({
                    "type": kind, "key": key, "code": code,
                    "windowsVirtualKeyCode": key_code, "modifiers": modifiers,
                });
                if let Some(t) = text.filter(|_| down) {
                    p["text"] = t.into();
                }
                if down && key.eq_ignore_ascii_case("a") && modifiers & 6 != 0 {
                    p["commands"] = json!(["selectAll"]);
                }
                self.cdp.send(Some(&need()?), "Input.dispatchKeyEvent", p);
                Ok(())
            }
            UserInput::Text { text } => {
                send(&need()?, "Input.insertText", json!({ "text": text })).await
            }
            UserInput::Navigate { url } => {
                let url = crate::action::parse_web_url(&url)?;
                if let Some(a) = self.pinned() {
                    crate::action::check_site(a, &url)?;
                }
                if let Some(h) = url.host_str() {
                    self.egress.visiting(h);
                }
                let tab = if sid.is_some() {
                    tab
                } else {
                    self.new_tab().await?
                };
                let sid = self.tab_sid(tab)?;
                self.cdp
                    .send(Some(&sid), "Page.navigate", json!({ "url": url.as_str() }));
                Ok(())
            }
            UserInput::Back | UserInput::Forward => {
                let sid = need()?;
                let by = if matches!(input, UserInput::Back) {
                    -1
                } else {
                    1
                };
                match self.history_entry(&sid, by).await? {
                    Some(id) => {
                        send(
                            &sid,
                            "Page.navigateToHistoryEntry",
                            json!({ "entryId": id }),
                        )
                        .await
                    }
                    None => Ok(()),
                }
            }
            UserInput::Reload => {
                self.cdp.send(Some(&need()?), "Page.reload", json!({}));
                Ok(())
            }
            UserInput::SwitchTab { tab } => {
                let mut st = self.state.lock();
                if st.tabs.contains_key(&tab) {
                    st.active = tab;
                }
                Ok(())
            }
            UserInput::CloseTab { tab } => {
                let target = self.with_tab(tab, |t| t.target_id.clone())?;
                self.close_target(tab, &target).await
            }
            UserInput::Dialog { accept, text } => {
                let Some(d) = self.state.lock().control.dialog.take() else {
                    return Ok(());
                };
                let mut p = json!({ "accept": accept });
                if let Some(t) = text {
                    p["promptText"] = t.into();
                }
                send(&d.sid, "Page.handleJavaScriptDialog", p).await
            }
            UserInput::Files { paths } => {
                let Some((sid, node)) = self.state.lock().control.chooser.take() else {
                    return Ok(());
                };
                if paths.is_empty() {
                    return Ok(());
                }
                let p = json!({ "files": paths, "backendNodeId": node });
                send(&sid, "DOM.setFileInputFiles", p).await
            }
        }
    }
}
