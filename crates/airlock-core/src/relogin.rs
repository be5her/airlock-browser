//! Signing in again with a login the user stored, without the agent seeing it.
//!
//! The password is only ever put into a password field in the top document of the host
//! the user named, by the same script call that checks where it is. It is not typed, so
//! nothing can move the focus away underneath it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use airlock_vault::Login;
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::account::blocking;
use crate::approvals::{PageSays, Question};
use crate::error::{Code, Error, Result};
use crate::guard::Kind;
use crate::history::Event;
use crate::keys::Chord;
use crate::session::Session;
use crate::totp::Totp;

/// Sites lock accounts after a few wrong passwords, so there are never many tries.
const MOST: usize = 5;
const WINDOW: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub(crate) struct Attempts(Mutex<HashMap<String, Past>>);

#[derive(Default)]
struct Past {
    at: Vec<Instant>,
    /// Digest of a login the site did not accept.
    refused: Option<[u8; 32]>,
}

fn digest(l: &Login) -> [u8; 32] {
    let mut h = Sha256::new();
    for part in [&l.user, &l.password, l.totp.as_deref().unwrap_or_default()] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().into()
}

impl Attempts {
    fn begin(&self, account: &str, login: &Login) -> Result<()> {
        let mut all = self.0.lock();
        let past = all.entry(account.to_string()).or_default();
        if past.refused == Some(digest(login)) {
            return Err(Error::new(
                Code::AccountNotSignedIn,
                "the site did not accept the stored login before, so it is not tried again",
            )
            .hint("ask the user to sign in, or to correct the login in Airlock"));
        }
        past.at.retain(|t| t.elapsed() < WINDOW);
        if past.at.len() >= MOST {
            return Err(Error::new(
                Code::AccountNotSignedIn,
                "this account was signed in too often within an hour",
            )
            .hint("ask the user what keeps ending the login"));
        }
        past.at.push(Instant::now());
        Ok(())
    }

    fn refused(&self, account: &str, login: &Login) {
        if let Some(p) = self.0.lock().get_mut(account) {
            p.refused = Some(digest(login));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Stage {
    None,
    User,
    Password,
    Both,
    Code,
    /// Something like it, such as a form to choose a new password.
    Other,
}

/// What the page asks for, by the numbers of the fields.
#[derive(Debug, Deserialize)]
struct Form {
    stage: Stage,
    host: String,
    #[serde(default)]
    user: u32,
    #[serde(default)]
    password: u32,
    #[serde(default)]
    code: Vec<u32>,
    #[serde(default)]
    button: u32,
}

impl Session {
    /// Whether this session can sign its account in again.
    fn can_sign_in(&self) -> bool {
        let b = self.pinned().and(self.account.get());
        b.is_some_and(|b| !b.snapshot && b.has_login())
    }

    /// Signs in if `tab` ended up at the stored login's sign-in page.
    pub(crate) async fn sign_in_if_asked(
        self: &Arc<Self>,
        tab: u32,
        wanted: &url::Url,
    ) -> Result<()> {
        if !self.can_sign_in() {
            return Ok(());
        }
        let Ok(form) = self.login_form(tab).await else {
            return Ok(());
        };
        let b = self.account.get().expect("checked");
        // A password alone is how sites ask again before something serious.
        if !matches!(form.stage, Stage::User | Stage::Both)
            || b.login_host().as_deref() != Some(&*form.host)
        {
            return Ok(());
        }
        if let Err(e) = self.sign_in_again(tab).await {
            self.notice(format!("the login has expired. {}", e.message));
            return Ok(());
        }
        let here = self.with_tab(tab, |t| t.url.clone())?;
        if here != wanted.as_str() {
            self.navigate_tab(tab, wanted).await?;
        }
        Ok(())
    }

    /// Signs the account in with what the user stored.
    pub(crate) async fn sign_in_again(self: &Arc<Self>, tab: u32) -> Result<()> {
        let b = self
            .pinned()
            .and(self.account.get())
            .ok_or_else(|| Error::bad("this session has no account"))?;
        if b.snapshot {
            return Err(Error::bad("this is a read-only copy of an account").hint(
                "sign in again in a session that has the account open, then open a new copy",
            ));
        }
        let l = b.lease.clone();
        let login = blocking(move || l.login()).await?.ok_or_else(|| {
            Error::new(
                Code::UserOnly,
                "the user has not stored a login for this account",
            )
            .hint("use ask_user so that they sign in here, or ask them to store one in Airlock")
        })?;
        let account = &b.account().id;
        b.attempts.begin(account, &login)?;
        b.hide_login(&login);

        // Requests that belong to signing in need no question.
        struct Signing<'a>(&'a Session);
        impl Drop for Signing<'_> {
            fn drop(&mut self) {
                self.0.state.lock().consent.signing_in = false;
            }
        }
        self.state.lock().consent.signing_in = true;
        let _signing = Signing(self);
        let done = self.enter_login(tab, &login).await;
        if done
            .as_ref()
            .is_err_and(|e| e.code == Code::AccountNotSignedIn)
        {
            b.attempts.refused(account, &login);
        }
        self.log(Event::SignedIn {
            error: done.as_ref().err().map(|e| e.message.clone()),
        });
        done?;
        self.save_account(false).await?;
        self.notice("signed in again with the stored login");
        Ok(())
    }

    async fn enter_login(self: &Arc<Self>, tab: u32, login: &Login) -> Result<()> {
        let url = url::Url::parse(&login.url).map_err(|e| Error::bad(e.to_string()))?;
        let host = url.host_str().unwrap_or_default().to_string();
        let mut form = self.login_form(tab).await?;
        if form.stage == Stage::None || form.host != host {
            self.navigate_tab(tab, &url).await?;
            form = self.next_form(tab, None).await?;
            if form.stage == Stage::None {
                return Err(Error::bad("the site does not ask for a login")
                    .hint("it is probably signed in already; navigate to the page you need"));
            }
        }
        let mut seen: Vec<Stage> = Vec::new();
        loop {
            self.agents_turn()?;
            let stage = form.stage;
            if stage == Stage::None {
                return Ok(());
            }
            if form.host != host {
                return Err(Error::new(
                    Code::UserOnly,
                    format!(
                        "the site asks for the login on {}, and it is stored for {host}",
                        form.host
                    ),
                )
                .hint("use ask_user so that the user signs in here"));
            }
            if seen.contains(&stage) || stage == Stage::User && seen.contains(&Stage::Both) {
                return Err(Error::new(
                    Code::AccountNotSignedIn,
                    "the site did not accept the stored login",
                )
                .hint("use ask_user so that the user signs in here"));
            }
            let last = match stage {
                Stage::User | Stage::Both => {
                    self.fill(tab, &url, form.user, &login.user, false).await?;
                    if stage == Stage::Both {
                        self.fill(tab, &url, form.password, &login.password, true)
                            .await?;
                    }
                    form.user
                }
                Stage::Password => {
                    if !seen.contains(&Stage::User) {
                        // Without a name before it, this confirms something else.
                        let top = self.with_tab(tab, |t| t.url.clone())?;
                        let q = Question {
                            action: "Enter the stored password, which the site asks for again"
                                .into(),
                            page: PageSays::default(),
                            ..self.question(&top)
                        };
                        let key = format!("password {top}");
                        self.consent(tab, Kind::Security, q, key, None).await?;
                    }
                    self.fill(tab, &url, form.password, &login.password, true)
                        .await?;
                    form.password
                }
                Stage::Code => {
                    let Some(key) = &login.totp else {
                        return Err(Error::new(
                            Code::UserOnly,
                            "the site asks for a one-time code",
                        )
                        .hint("use ask_user so that the user enters it here"));
                    };
                    let code = Totp::parse(key)?.code().await;
                    match &form.code[..] {
                        [one] => self.fill(tab, &url, *one, &code, true).await?,
                        // One box for each digit.
                        many => {
                            for (n, c) in many.iter().zip(code.chars()) {
                                self.fill(tab, &url, *n, &c.to_string(), true).await?;
                            }
                        }
                    }
                    form.code[0]
                }
                Stage::Other | Stage::None => {
                    return Err(
                        Error::new(Code::UserOnly, "the site asks for something else")
                            .hint("use ask_user so that the user signs in here"),
                    );
                }
            };
            seen.push(stage);
            form = self.submit_login(tab, &form, last).await?;
        }
    }

    async fn login_form(self: &Arc<Self>, tab: u32) -> Result<Form> {
        let frame = self.with_tab(tab, |t| t.main_frame.clone())?;
        let v = self.page_call(tab, &frame, "loginForm()").await?;
        serde_json::from_value(v).map_err(|e| Error::new(Code::Internal, e.to_string()))
    }

    /// Waits for the page to ask for something else than `now`, or for nothing.
    async fn next_form(self: &Arc<Self>, tab: u32, now: Option<Stage>) -> Result<Form> {
        let until = Instant::now() + Duration::from_secs(12);
        let mut clear: Option<Instant> = None;
        loop {
            self.wait_for_page(tab).await;
            match self.login_form(tab).await {
                // Between two steps there is often nothing for a moment.
                Ok(f) if f.stage == Stage::None => {
                    if clear.get_or_insert_with(Instant::now).elapsed()
                        > Duration::from_millis(1200)
                    {
                        return Ok(f);
                    }
                }
                Ok(f) if Some(f.stage) != now || Instant::now() > until => return Ok(f),
                Err(e) if Instant::now() > until => return Err(e),
                _ => clear = None,
            }
            self.agents_turn()?;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    async fn submit_login(self: &Arc<Self>, tab: u32, form: &Form, field: u32) -> Result<Form> {
        let frame = self.with_tab(tab, |t| t.main_frame.clone())?;
        let sid = self.tab_sid(tab)?;
        self.page_call(tab, &frame, &format!("focusOnly({field})"))
            .await?;
        let posts = |t: &mut crate::session::Tab| t.posts;
        let before = self.with_tab(tab, posts)?;
        self.watch(tab, false);
        self.press(tab, &sid, &Chord::parse("Enter")?).await?;
        self.settle(tab, Some(&frame), Duration::from_secs(5)).await;
        // Some forms only listen to their button.
        if let Ok(f) = self.login_form(tab).await
            && f.stage == form.stage
            && f.button != 0
            && self.with_tab(tab, posts)? == before
        {
            let _ = self
                .page_call(tab, &frame, &format!("pressLogin({})", f.button))
                .await;
        }
        self.next_form(tab, Some(form.stage)).await
    }

    /// Puts a value into a field, if it still is where it belongs.
    async fn fill(
        self: &Arc<Self>,
        tab: u32,
        url: &url::Url,
        n: u32,
        value: &str,
        secret: bool,
    ) -> Result<()> {
        let sites = self.pinned().map(|a| a.sites.clone()).unwrap_or_default();
        let place = json!({ "origin": url.origin().ascii_serialization(), "sites": sites });
        let frame = self.with_tab(tab, |t| t.main_frame.clone())?;
        self.watch(tab, false);
        let call = format!("fillLogin({n}, {}, {secret}, {place})", json!(value));
        let v = self.page_call(tab, &frame, &call).await?;
        match v["err"].as_str() {
            None => Ok(()),
            Some(why) => Err(Error::new(
                Code::UserOnly,
                format!("the stored login was not entered: {why}"),
            )
            .hint("use ask_user so that the user signs in here")),
        }
    }
}
