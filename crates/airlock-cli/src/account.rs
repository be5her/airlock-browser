//! `airlock account`: the user's side of the vault. Signing in happens in a visible
//! browser window that no agent can reach.

use std::io::BufRead;
use std::sync::Arc;

use airlock_core::vault::{Guard, Login, Vault, parse_site};
use airlock_core::{Code, Engine, EngineConfig, Error, Finish, Result, SignedIn, sites_for};
use clap::{Subcommand, ValueEnum};
use zeroize::Zeroizing;

#[derive(Clone, Copy, ValueEnum)]
pub enum GuardArg {
    /// Ask before anything sensitive.
    Sensitive,
    /// Ask before anything that changes data.
    EveryChange,
    /// Let nothing through that changes data.
    ReadOnly,
}

impl From<GuardArg> for Guard {
    fn from(g: GuardArg) -> Self {
        match g {
            GuardArg::Sensitive => Guard::Sensitive,
            GuardArg::EveryChange => Guard::EveryChange,
            GuardArg::ReadOnly => Guard::ReadOnly,
        }
    }
}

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
    /// Choose how much an agent may do with an account on its own.
    Guard { name: String, mode: GuardArg },
    /// Store a name and password, so that an expired login is renewed by itself. The
    /// agent does not see them.
    Password {
        name: String,
        /// The page that asks for the login, instead of the account's address.
        #[arg(long)]
        url: Option<String>,
        /// Forget what is stored.
        #[arg(long, conflicts_with = "url")]
        remove: bool,
    },
    /// Protect all accounts with a passphrase, change it, or remove it.
    Passphrase {
        #[arg(long)]
        remove: bool,
    },
    /// Go back to the login from before the last session that changed it.
    Undo { name: String },
    /// List stored accounts.
    List,
    /// Delete an account and its stored login.
    Remove { name: String },
}

pub async fn run(cmd: AccountCommand, cfg: EngineConfig) -> Result<()> {
    let engine = Engine::new(cfg);
    if !matches!(cmd, AccountCommand::Passphrase { .. }) {
        unlock(&engine).await?;
    }
    match cmd {
        AccountCommand::Guard { name, mode } => {
            existing(&engine).await?.set_guard(&name, mode.into())?;
            println!("Sessions that are open now keep what they had.");
        }
        AccountCommand::Password { name, url, remove } => {
            let home = existing(&engine).await?.account(&name)?.home;
            if remove {
                engine.set_login(&name, None).await?;
                println!("Forgotten.");
            } else {
                let login = ask_login(url.unwrap_or(home))?;
                engine.set_login(&name, Some(login)).await?;
                println!("Stored. {name:?} is signed in again by itself when it has to be.");
            }
        }
        AccountCommand::Passphrase { remove } => passphrase(&engine, remove).await?,
        AccountCommand::Add { name, url, sites } => {
            let (_, all) = sites_for(&url, &sites)?;
            println!("Account {name:?} can be used on: {}", all.join(", "));
            let done = engine.add_account(&name, &url, &sites, finish()).await?;
            report(&name, done);
        }
        AccountCommand::Login { name, url } => {
            existing(&engine).await?;
            let done = engine.sign_in(&name, url.as_deref(), finish()).await?;
            report(&name, done);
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
                let login = match a.login {
                    Some(_) => "  (signs in by itself)",
                    None => "",
                };
                println!("{:<24} {}{state}{login}", a.alias, a.sites.join(", "));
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

/// Runs a sign-in until the user presses Enter or closes the window.
async fn finish() -> Finish {
    println!("Sign in in the browser window, then press Enter here or close the window.");
    let (enter, entered) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        // At end of input nobody can press Enter; wait for the window instead.
        if std::io::stdin().lock().read_line(&mut line).unwrap_or(0) > 0 {
            let _ = enter.send(());
        } else {
            std::mem::forget(enter);
        }
    });
    tokio::select! {
        _ = entered => Finish::Save,
        _ = tokio::signal::ctrl_c() => Finish::Cancel,
    }
}

fn report(name: &str, done: SignedIn) {
    match done {
        SignedIn::Saved => {
            println!("Saved. An agent can now open a session with account {name:?}.");
        }
        SignedIn::Nothing => println!(
            "The account's sites stored nothing in the browser, so this is probably not signed in. If the login lives on another site, give all of them with: airlock account sites {name} DOMAIN..."
        ),
        SignedIn::Partly(why) => eprintln!(
            "The browser went away before everything was saved ({why}). If the account turns out not to be signed in, repeat this and press Enter while the window is still open."
        ),
    }
}

/// Asks for the vault's passphrase if it has one.
pub async fn unlock(engine: &Arc<Engine>) -> Result<()> {
    if engine.vault_locked().await? {
        engine.unlock_vault(ask_passphrase("Passphrase: ")?).await?;
    }
    Ok(())
}

fn ask_login(url: String) -> Result<Login> {
    println!("Airlock opens {url} for it, and enters it nowhere else.");
    let user = rprompt("Name or email: ")?;
    let password = ask_passphrase("Password: ")?.to_string();
    let totp = ask_passphrase("Key of the authenticator app, if there is one: ")?;
    Ok(Login {
        url,
        user,
        password,
        totp: Some(totp.trim().to_string()).filter(|t| !t.is_empty()),
    })
}

fn rprompt(prompt: &str) -> Result<String> {
    use std::io::Write;
    print!("{prompt}");
    let mut line = String::new();
    let _ = std::io::stdout().flush();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(_) => Ok(line.trim().to_string()),
        Err(e) => Err(Error::new(Code::BadRequest, e.to_string())),
    }
}

fn ask_passphrase(prompt: &str) -> Result<Zeroizing<String>> {
    rpassword::prompt_password(prompt)
        .map(Zeroizing::new)
        .map_err(|e| Error::new(Code::BadRequest, format!("no passphrase: {e}")))
}

async fn passphrase(engine: &Arc<Engine>, remove: bool) -> Result<()> {
    let dir = &engine.config().vault.dir;
    let current = if Vault::is_locked(dir)? {
        let p = ask_passphrase("Current passphrase: ")?;
        engine.unlock_vault(p.clone()).await?;
        Some(p)
    } else if remove {
        println!("There is no passphrase.");
        return Ok(());
    } else {
        None
    };
    let new = if remove {
        None
    } else {
        let p = ask_passphrase("New passphrase: ")?;
        if ask_passphrase("Again: ")? != p {
            return Err(Error::new(Code::BadRequest, "those were not the same"));
        }
        Some(p)
    };
    engine.set_passphrase(current, new).await?;
    println!(
        "{}",
        if remove {
            "Removed."
        } else {
            "Set. There is no way to recover it."
        }
    );
    Ok(())
}
