//! `airlock account`: the user's side of the vault. Signing in happens in a visible
//! browser window that no agent can reach.

use std::io::BufRead;
use std::sync::Arc;
use std::time::Duration;

use airlock_core::vault::{Vault, covers, parse_site, site_of};
use airlock_core::{Code, Engine, EngineConfig, Error, OpenOptions, Result, Step, parse_web_url};
use clap::Subcommand;

#[derive(Subcommand)]
pub enum AccountCommand {
    /// Store a new account: opens a browser window for you to sign in.
    Add {
        /// Short name the agent will use, such as "github-work".
        name: String,
        /// Address of the site or its sign-in page.
        url: String,
        /// Site the account may be used on, instead of the one in URL. Repeatable.
        #[arg(long = "site", value_name = "DOMAIN")]
        sites: Vec<String>,
    },
    /// Sign in again, for example after the login expired.
    Login {
        name: String,
        /// Page to open instead of the stored one.
        #[arg(long)]
        url: Option<String>,
    },
    /// Show or replace the sites an account may be used on.
    Sites {
        name: String,
        #[arg(value_name = "DOMAIN")]
        sites: Vec<String>,
    },
    /// Go back to the login from before the last session that changed it.
    Undo { name: String },
    /// List stored accounts.
    List,
    /// Delete an account and its stored login.
    Remove { name: String },
}

pub async fn run(cmd: AccountCommand, cfg: EngineConfig) -> Result<()> {
    let engine = Engine::new(EngineConfig {
        interactive: true,
        headless: false,
        warm_sessions: 0,
        block_trackers: false,
        max_tabs: 100,
        ..cfg
    });
    match cmd {
        AccountCommand::Add { name, url, sites } => {
            let url = parse_web_url(&url)?;
            let host = url.host_str().unwrap_or_default();
            let sites = if sites.is_empty() {
                vec![site_of(&parse_site(host)?)]
            } else {
                parse_sites(&sites)?
            };
            if !covers(&sites, host) {
                return Err(Error::new(
                    Code::BadRequest,
                    format!("--site has to include the site of the address, {host}"),
                ));
            }
            let vault = engine.vault().await?;
            vault.add(&name, url.as_str(), sites.clone())?;
            println!("Account {name:?} can be used on: {}", sites.join(", "));
            if let Err(e) = sign_in(&engine, &name, url.as_str()).await {
                let _ = vault.remove(&name);
                return Err(e);
            }
        }
        AccountCommand::Login { name, url } => {
            let home = existing(&engine).await?.account(&name)?.home;
            sign_in(&engine, &name, &url.unwrap_or(home)).await?;
        }
        AccountCommand::Sites { name, sites } => {
            let vault = existing(&engine).await?;
            if !sites.is_empty() {
                vault.set_sites(&name, parse_sites(&sites)?)?;
            }
            println!("{}", vault.account(&name)?.sites.join("\n"));
        }
        AccountCommand::Undo { name } => {
            if existing(&engine).await?.undo(&name)? {
                println!("Went back to the previous login of {name:?}. Run this again to return.");
            } else {
                println!("There is no earlier login of {name:?}.");
            }
        }
        AccountCommand::List => {
            let all = engine.accounts().await?;
            if all.is_empty() {
                println!("No accounts yet. Add one with: airlock account add NAME URL");
            }
            for a in all {
                let state = if a.saved.is_some() {
                    ""
                } else {
                    "  (not signed in)"
                };
                println!("{:<24} {}{state}", a.alias, a.sites.join(", "));
            }
        }
        AccountCommand::Remove { name } => {
            existing(&engine).await?.remove(&name)?;
            println!("Removed {name:?} and its stored login.");
        }
    }
    Ok(())
}

fn parse_sites(sites: &[String]) -> Result<Vec<String>> {
    sites.iter().map(|s| Ok(parse_site(s)?)).collect()
}

/// The vault, without creating one just to find it empty.
async fn existing(engine: &Arc<Engine>) -> Result<Arc<Vault>> {
    if !Vault::exists(&engine.config().vault.dir) {
        return Err(Error::new(
            Code::AccountNotFound,
            "there are no accounts yet",
        ));
    }
    engine.vault().await
}

async fn sign_in(engine: &Arc<Engine>, name: &str, url: &str) -> Result<()> {
    let s = engine
        .open_session(OpenOptions {
            account: Some(name.into()),
            ..Default::default()
        })
        .await?;
    println!("Sign in in the browser window, then press Enter here or close the window.");
    let go = Step {
        action: "navigate".into(),
        url: Some(url.into()),
        ..Default::default()
    };
    // The user can still go elsewhere in the window, so a failed load is no reason
    // to stop.
    let page = s.clone();
    let load = tokio::spawn(async move {
        let failed = match page.act(&[go], None).await {
            Ok(r) => r.error,
            Err(e) => Some(e),
        };
        if let Some(e) = failed {
            eprintln!("The page did not load: {}", e.message);
        }
    });

    let (enter, mut entered) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        // At end of input nobody can press Enter; wait for the window instead.
        if std::io::stdin().lock().read_line(&mut line).unwrap_or(0) > 0 {
            let _ = enter.send(());
        } else {
            std::mem::forget(enter);
        }
    });
    let mut saved = false;
    let mut tick = tokio::time::interval(Duration::from_secs(3));
    tick.tick().await;
    loop {
        tokio::select! {
            _ = &mut entered => break,
            _ = tokio::signal::ctrl_c() => {
                engine.shutdown().await;
                return Err(Error::new(Code::BadRequest, "cancelled"));
            }
            _ = tick.tick() => {
                if s.is_empty() || engine.session(&s.id).await.is_err() {
                    break;
                }
                // The window can disappear at any moment; have the latest state safe.
                saved |= s.save_account(false).await.is_ok();
            }
        }
    }
    load.abort();
    let complete = s.save_account(true).await;
    saved |= complete.is_ok();
    engine.shutdown().await;
    if !saved {
        return Err(Error::new(
            Code::VaultUnavailable,
            "the login could not be saved; please try again",
        ));
    }
    if let Err(e) = complete {
        eprintln!(
            "The browser went away before everything was saved ({}). If the account turns out not to be signed in, repeat this and press Enter while the window is still open.",
            e.message
        );
        return Ok(());
    }
    if s.account_is_empty().await {
        println!(
            "The account's sites stored nothing in the browser, so this is probably not signed in. If the login lives on another site, add it with: airlock account sites {name} DOMAIN..."
        );
        return Ok(());
    }
    println!("Saved. An agent can now open a session with account {name:?}.");
    Ok(())
}
