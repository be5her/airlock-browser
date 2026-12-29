//! Signing in: the user does it, in a visible window no agent is connected to.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use airlock_vault::{covers, parse_site, site_of};

use crate::action::{Step, parse_web_url};
use crate::engine::{Engine, OpenOptions};
use crate::error::{Code, Error, Result};

/// How a sign-in ended.
#[derive(Debug)]
pub enum SignedIn {
    Saved,
    /// The account's sites stored nothing, so this probably is no login.
    Nothing,
    /// The window went away before everything was read.
    Partly(String),
}

/// What tells the end of a sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Save,
    Cancel,
}

/// The sites an account is for: those given, or the one of its address.
pub fn sites_for(url: &str, sites: &[String]) -> Result<(url::Url, Vec<String>)> {
    let url = parse_web_url(url)?;
    let host = url.host_str().unwrap_or_default();
    let sites = if sites.is_empty() {
        vec![site_of(&parse_site(host)?)]
    } else {
        sites
            .iter()
            .map(|s| Ok(parse_site(s)?))
            .collect::<Result<_>>()?
    };
    if !covers(&sites, host) {
        return Err(Error::bad(format!(
            "the sites have to include the one of the address, {host}"
        )));
    }
    Ok((url, sites))
}

impl Engine {
    /// Stores a new account by letting the user sign in. Nothing is kept if that
    /// does not work out.
    pub async fn add_account(
        self: &Arc<Self>,
        name: &str,
        url: &str,
        sites: &[String],
        finish: impl Future<Output = Finish>,
    ) -> Result<SignedIn> {
        let (url, sites) = sites_for(url, sites)?;
        let vault = self.vault().await?;
        vault.add(name, url.as_str(), sites)?;
        let done = self.sign_in(name, Some(url.as_str()), finish).await;
        if done.is_err() {
            let _ = vault.remove(name);
        }
        done
    }

    /// Opens a visible browser with the account's current state and stores what the
    /// user leaves behind, when `finish` says so or the window is closed.
    pub async fn sign_in(
        self: &Arc<Self>,
        name: &str,
        url: Option<&str>,
        finish: impl Future<Output = Finish>,
    ) -> Result<SignedIn> {
        let home = self.vault().await?.account(name)?.home;
        let engine = self.interactive();
        let done = engine
            .sign_in_here(name, url.unwrap_or(&home), finish)
            .await;
        engine.shutdown().await;
        done
    }

    async fn sign_in_here(
        self: &Arc<Self>,
        name: &str,
        url: &str,
        finish: impl Future<Output = Finish>,
    ) -> Result<SignedIn> {
        let s = self
            .open_session(OpenOptions {
                account: Some(name.into()),
                ..Default::default()
            })
            .await?;
        // A cancelled sign-in must leave the login that was there.
        let account = s.account.get().expect("opened with an account");
        account.set_draft(true);
        let go = Step {
            action: "navigate".into(),
            url: Some(url.into()),
            ..Default::default()
        };
        // The user can go elsewhere in the window, so a failed load is no reason to
        // stop; the page says what went wrong.
        let page = s.clone();
        let load = tokio::spawn(async move { page.act(&[go], None).await.map(drop) });
        let mut saved = false;
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        tick.tick().await;
        tokio::pin!(finish);
        loop {
            tokio::select! {
                f = &mut finish => match f {
                    Finish::Save => break,
                    Finish::Cancel => {
                        load.abort();
                        return Err(Error::bad("cancelled"));
                    }
                },
                _ = tick.tick() => {
                    if s.is_empty() || self.session(&s.id).await.is_err() {
                        break;
                    }
                    // The window can disappear at any moment; have the latest state here.
                    saved |= s.save_account(false).await.is_ok();
                }
            }
        }
        load.abort();
        let last = s.save_account(true).await;
        if last.is_ok() || saved {
            account.commit().await?;
        }
        let empty = s.account_is_empty().await;
        match last {
            Ok(()) if empty => Ok(SignedIn::Nothing),
            Ok(()) => Ok(SignedIn::Saved),
            Err(e) if saved => Ok(SignedIn::Partly(e.message)),
            Err(_) => Err(Error::new(
                Code::VaultUnavailable,
                "the login could not be saved; please try again",
            )),
        }
    }
}
