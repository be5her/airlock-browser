//! What the windows can ask for. `capabilities/` says which window may ask for what.

use std::sync::Arc;

use airlock_core::approvals::{Answer, Pending, Picture};
use airlock_core::history::{Entry, History, Record};
use airlock_core::recall::{Digest, Found};
use airlock_core::vault::journal::Health;
use airlock_core::vault::{Account, Guard, Login, Vault, parse_site};
use airlock_core::{
    Client, Code, Error, Finish, Kind, Pause, ScreenFrame, Session, SessionInfo, SignedIn,
    UserInput, data_dir,
};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::settings::Settings;
use crate::updates;
use crate::{App, Shown};

type Answered<T> = Result<T, String>;

/// Hints are written for agents, so only the message is shown.
fn say(e: Error) -> String {
    let mut m = e.message;
    if let Some(c) = m.get(..1) {
        m = c.to_uppercase() + &m[1..];
    }
    m
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    locked: bool,
    /// Whether opening the vault takes a passphrase.
    passphrase: bool,
    accounts: Vec<Account>,
    /// In the order in which they were opened.
    sessions: Vec<SessionInfo>,
    /// Programs that are connected from outside.
    clients: Vec<Client>,
    signing_in: Option<String>,
    settings: Settings,
    /// Settings were changed but not applied yet.
    stale: bool,
    problems: Vec<String>,
    /// Path of the command-line tool that agents start.
    cli: String,
    cli_found: bool,
    update: updates::Shown,
}

#[tauri::command]
pub async fn overview(app: State<'_, App>) -> Answered<Overview> {
    let engine = app.engine();
    let mut problems: Vec<_> = {
        let p = app.problems.lock();
        let all = [&p.settings, &p.link, &p.browser];
        all.into_iter().flatten().cloned().collect()
    };
    let locked = engine.vault_locked().await.unwrap_or(false);
    let dir = engine.config().vault.dir.clone();
    let passphrase = tokio::task::spawn_blocking(move || Vault::is_locked(&dir)).await;
    let accounts = match engine.accounts().await {
        Ok(a) => a,
        Err(e) if e.code == Code::VaultLocked => Vec::new(),
        Err(e) => {
            problems.push(say(e));
            Vec::new()
        }
    };
    let mut sessions: Vec<_> = engine.sessions().await.iter().map(|s| s.info()).collect();
    sessions.sort_by(|a, b| (a.started, &a.id).cmp(&(b.started, &b.id)));
    let cli = std::env::current_exe()
        .unwrap_or_default()
        .with_file_name(format!("airlock{}", std::env::consts::EXE_SUFFIX));
    let settings = app.settings.lock().clone();
    Ok(Overview {
        locked,
        passphrase: matches!(passphrase, Ok(Ok(true))),
        accounts,
        sessions,
        clients: engine.clients(),
        signing_in: app.signing_in.lock().as_ref().map(|s| s.name.clone()),
        stale: !settings.same_engine(&app.running.lock().applied),
        update: app.updates.shown(settings.beta_builds),
        settings,
        problems,
        cli_found: cli.is_file(),
        cli: cli.display().to_string(),
    })
}

#[derive(Serialize)]
pub struct Asked {
    #[serde(flatten)]
    pending: Pending,
    /// What the agent has written last, if it works in the app.
    writes: Option<String>,
}

#[tauri::command]
pub fn pending(app: State<'_, App>) -> Vec<Asked> {
    let asked = |p: Pending| Asked {
        writes: app.tasks.last_words(&p.question.session),
        pending: p,
    };
    app.approvals.pending().into_iter().map(asked).collect()
}

#[tauri::command]
pub fn picture(app: State<'_, App>, id: u64) -> Option<Picture> {
    app.approvals.picture(id)
}

/// Returns false when nobody asks that any more.
#[tauri::command]
pub async fn answer(app: State<'_, App>, id: u64, answer: Answer) -> Answered<bool> {
    let asked = app.approvals.pending().into_iter().find(|p| p.id == id);
    let goes_on = |p: &Pending| answer != Answer::Deny || p.question.kind == Some(Kind::Handoff);
    // The agent can only go on with a page that the user has given back.
    if let Some(p) = asked.filter(goes_on)
        && let Ok(s) = session(&app, &p.question.session).await
    {
        s.give_back();
    }
    Ok(app.approvals.answer(id, answer))
}

/// Opens a session in the main window.
#[tauri::command]
pub fn show_session(handle: AppHandle, app: State<'_, App>, session: String) {
    *app.shown.lock() = Some(Shown::Session { id: session });
    crate::show_main(&handle);
}

/// What the main window should open, once.
#[tauri::command]
pub fn take_shown(app: State<'_, App>) -> Option<Shown> {
    app.shown.lock().take()
}

async fn session(app: &App, id: &str) -> Answered<Arc<Session>> {
    app.engine()
        .sessions()
        .await
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| "This session has ended".into())
}

/// Sends pictures of a session until another one is watched.
#[tauri::command]
pub async fn watch_session(
    app: State<'_, App>,
    session: String,
    frames: Channel<Arc<ScreenFrame>>,
) -> Answered<()> {
    let s = self::session(&app, &session).await?;
    let mut screen = s.screen();
    drop(s);
    let id = frames.id();
    let task = tokio::spawn(async move {
        loop {
            let frame = screen.borrow_and_update().clone();
            if let Some(f) = frame
                && frames.send(f).is_err()
            {
                return;
            }
            if screen.changed().await.is_err() {
                return;
            }
        }
    });
    app.watch(Some((id, task.abort_handle())));
    Ok(())
}

/// Stops the pictures of one channel, and not those of a newer one.
#[tauri::command]
pub fn unwatch(app: State<'_, App>, channel: u32) {
    let mut watching = app.watching.lock();
    if let Some((_, task)) = watching.take_if(|(id, _)| *id == channel) {
        task.abort();
    }
}

#[tauri::command]
pub async fn take_over(app: State<'_, App>, session: String) -> Answered<()> {
    let s = self::session(&app, &session).await?;
    s.take_control().map_err(say)
}

#[tauri::command]
pub async fn give_back(app: State<'_, App>, session: String) -> Answered<()> {
    self::session(&app, &session).await?.give_back();
    Ok(())
}

#[tauri::command]
pub async fn send_input(app: State<'_, App>, session: String, input: UserInput) -> Answered<()> {
    // Paths come from the file dialog only.
    if matches!(input, UserInput::Files { .. }) {
        return Err("Choose files with the dialog".into());
    }
    let s = self::session(&app, &session).await?;
    s.user_input(input).await.map_err(say)
}

/// Asks the user for the files a page wants.
#[tauri::command]
pub async fn choose_files(
    window: WebviewWindow,
    app: State<'_, App>,
    session: String,
) -> Answered<()> {
    let s = self::session(&app, &session).await?;
    let (tx, rx) = oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .pick_files(move |files| drop(tx.send(files)));
    let files = rx.await.ok().flatten().unwrap_or_default();
    let paths = files
        .into_iter()
        .filter_map(|f| f.into_path().ok())
        .collect();
    s.user_input(UserInput::Files { paths }).await.map_err(say)
}

#[tauri::command]
pub async fn close_session(app: State<'_, App>, session: String) -> Answered<()> {
    let why = "you ended it";
    let engine = app.engine();
    // A task would open another one.
    if let Some(t) = self::session(&app, &session).await?.info().task {
        app.tasks.end(&t, why).await;
        return Ok(());
    }
    engine.close_because(&session, why).await.map_err(say)
}

/// Lets the next step of an agent from outside wait, or go on.
#[tauri::command]
pub async fn pause_session(app: State<'_, App>, session: String, pause: bool) -> Answered<()> {
    let s = self::session(&app, &session).await?;
    s.set_pause(if pause { Pause::Hold } else { Pause::Off });
    Ok(())
}

/// What has happened in a session, from one entry on.
#[tauri::command]
pub async fn session_entries(
    app: State<'_, App>,
    session: String,
    from: usize,
) -> Answered<Vec<Entry>> {
    Ok(self::session(&app, &session).await?.entries(from))
}

/// Reserves the one sign-in that can run at a time. The result tells it when the user
/// is done.
fn begin(app: &App, name: &str) -> Answered<impl Future<Output = Finish> + use<>> {
    let mut slot = app.signing_in.lock();
    if let Some(s) = &*slot {
        return Err(format!("Finish signing in to {:?} first", s.name));
    }
    let (tx, rx) = oneshot::channel();
    *slot = Some(crate::SigningIn {
        name: name.into(),
        finish: Some(tx),
    });
    Ok(async { rx.await.unwrap_or(Finish::Cancel) })
}

fn end(app: &App, name: &str, done: Result<SignedIn, Error>) -> Answered<String> {
    *app.signing_in.lock() = None;
    match done {
        Ok(SignedIn::Saved) => Ok(format!("Saved. Agents can now use {name:?}.")),
        Ok(SignedIn::Nothing) => Ok(format!(
            "The sites of {name:?} stored nothing in the browser, so you are probably not signed in. If the login lives on another site, add that site to the account."
        )),
        Ok(SignedIn::Partly(why)) => Ok(format!(
            "The browser closed before everything was saved ({why}). If {name:?} turns out not to be signed in, sign in again and press Save while the window is still open."
        )),
        Err(e) => Err(say(e)),
    }
}

#[tauri::command]
pub async fn add_account(
    app: State<'_, App>,
    name: String,
    url: String,
    sites: Vec<String>,
) -> Answered<String> {
    let name = name.trim();
    let finish = begin(&app, name)?;
    let engine = app.engine();
    let added = engine.add_account(name, url.trim(), &sites, finish);
    let done = added.await;
    end(&app, name, done)
}

#[tauri::command]
pub async fn sign_in(app: State<'_, App>, name: String) -> Answered<String> {
    let finish = begin(&app, &name)?;
    let done = app.engine().sign_in(&name, None, finish).await;
    end(&app, &name, done)
}

#[tauri::command]
pub fn finish_sign_in(app: State<'_, App>, save: bool) {
    let mut slot = app.signing_in.lock();
    if let Some(tx) = slot.as_mut().and_then(|s| s.finish.take()) {
        let _ = tx.send(if save { Finish::Save } else { Finish::Cancel });
    }
}

/// Changes something about an account, away from the async threads.
pub async fn change<T: Send + 'static>(
    app: &App,
    f: impl FnOnce(&Arc<Vault>) -> Result<T, airlock_core::vault::Error> + Send + 'static,
) -> Answered<T> {
    let vault = app.engine().vault().await.map_err(say)?;
    tokio::task::spawn_blocking(move || f(&vault))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| say(e.into()))
}

#[tauri::command]
pub async fn set_sites(app: State<'_, App>, name: String, sites: Vec<String>) -> Answered<()> {
    change(&app, move |v| {
        let sites = sites
            .iter()
            .map(|s| parse_site(s))
            .collect::<Result<_, _>>()?;
        v.set_sites(&name, sites)
    })
    .await
}

#[tauri::command]
pub async fn set_guard(app: State<'_, App>, name: String, guard: Guard) -> Answered<()> {
    app.engine().set_guard(&name, guard).await.map_err(say)
}

/// Stores a name and password. They only ever go in this direction.
#[tauri::command]
pub async fn set_login(app: State<'_, App>, name: String, login: Login) -> Answered<()> {
    let engine = app.engine();
    engine.set_login(&name, Some(login)).await.map_err(say)
}

#[tauri::command]
pub async fn forget_login(app: State<'_, App>, name: String) -> Answered<()> {
    app.engine().set_login(&name, None).await.map_err(say)
}

#[tauri::command]
pub async fn history(app: State<'_, App>) -> Answered<History> {
    app.engine().history().await.map_err(say)
}

#[tauri::command]
pub async fn past_session(app: State<'_, App>, name: String) -> Answered<Record> {
    let r = app.engine().past_session(&name).await.map_err(say)?;
    // They are fetched one by one, as there may be hundreds.
    Ok(r.without_pictures())
}

/// The picture of one entry of a past session.
#[tauri::command]
pub async fn past_picture(
    app: State<'_, App>,
    name: String,
    entry: usize,
) -> Answered<Option<String>> {
    let r = app.engine().past_session(&name).await.map_err(say)?;
    Ok(r.picture(entry))
}

/// What came of these sessions. The window asks for a few at a time, since all of their
/// records have to be read.
#[tauri::command]
pub async fn history_digests(app: State<'_, App>, names: Vec<String>) -> Answered<Vec<Digest>> {
    app.engine().digests(names).await.map_err(say)
}

/// Looks through everything in these sessions.
#[tauri::command]
pub async fn search_history(
    app: State<'_, App>,
    names: Vec<String>,
    query: String,
) -> Answered<Vec<Found>> {
    let engine = app.engine();
    engine.search_history(names, &query).await.map_err(say)
}

/// Writes one session as plain text to where the user says, and tells where that was.
/// The window chooses neither the text nor the place.
#[tauri::command]
pub async fn export_session(
    window: WebviewWindow,
    app: State<'_, App>,
    name: String,
) -> Answered<Option<String>> {
    let text = app.engine().export_session(&name).await.map_err(say)?;
    let (tx, rx) = oneshot::channel();
    let short: String = name.chars().take(8).collect();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Save an unencrypted copy")
        .set_file_name(format!("airlock-session-{short}.txt"))
        .add_filter("Text", &["txt"])
        .save_file(move |file| drop(tx.send(file)));
    let Some(path) = rx.await.ok().flatten().and_then(|f| f.into_path().ok()) else {
        return Ok(None);
    };
    let to = path.clone();
    tokio::task::spawn_blocking(move || std::fs::write(to, text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("The copy could not be saved: {e}"))?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
pub async fn check_history(app: State<'_, App>) -> Answered<Vec<(String, Health)>> {
    app.engine().check_history().await.map_err(say)
}

#[tauri::command]
pub async fn clear_history(app: State<'_, App>) -> Answered<()> {
    app.tasks.put_away(None);
    app.engine().clear_history().await.map_err(say)
}

/// Returns false when there is no earlier login.
#[tauri::command]
pub async fn undo_account(app: State<'_, App>, name: String) -> Answered<bool> {
    change(&app, move |v| v.undo(&name)).await
}

#[tauri::command]
pub async fn remove_account(app: State<'_, App>, name: String) -> Answered<()> {
    change(&app, move |v| v.remove(&name)).await
}

#[tauri::command]
pub async fn unlock(app: State<'_, App>, passphrase: Zeroizing<String>) -> Answered<()> {
    app.engine().unlock_vault(passphrase).await.map_err(say)
}

#[tauri::command]
pub async fn lock(handle: AppHandle) -> Answered<()> {
    crate::lock(&handle).await.map_err(say)
}

#[tauri::command]
pub async fn set_passphrase(
    handle: AppHandle,
    app: State<'_, App>,
    current: Option<Zeroizing<String>>,
    new: Option<Zeroizing<String>>,
) -> Answered<()> {
    let done = app.engine().set_passphrase(current, new).await;
    crate::update_lock_item(&handle).await;
    done.map_err(say)
}

#[tauri::command]
pub fn save_settings(app: State<'_, App>, settings: Settings) -> Answered<()> {
    let mut settings = settings.checked()?;
    let mut current = app.settings.lock();
    // Has its own command.
    settings.beta_builds = current.beta_builds;
    settings
        .save(&data_dir())
        .map_err(|e| format!("The settings could not be saved: {e}"))?;
    *current = settings;
    app.problems.lock().settings = None;
    Ok(())
}

/// Starts the browser again with the saved settings, which ends the open sessions.
#[tauri::command]
pub async fn apply_settings(handle: AppHandle) {
    crate::replace_engine(&handle).await;
}

#[tauri::command]
pub async fn check_updates(handle: AppHandle) -> Answered<()> {
    updates::check(&handle).await
}

#[tauri::command]
pub async fn download_update(handle: AppHandle) -> Answered<()> {
    updates::download(&handle).await
}

/// Ends the open sessions and the app. The installer starts it again.
#[tauri::command]
pub async fn install_update(handle: AppHandle) -> Answered<()> {
    updates::install(&handle).await
}

/// Opens the page of the offered version, or of all versions, in the user's browser.
#[tauri::command]
pub fn open_release(app: State<'_, App>) -> Answered<()> {
    tauri_plugin_opener::open_url(app.updates.page(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_beta_builds(handle: AppHandle, app: State<'_, App>, on: bool) -> Answered<()> {
    {
        let mut current = app.settings.lock();
        let changed = Settings {
            beta_builds: on,
            ..current.clone()
        };
        changed
            .save(&data_dir())
            .map_err(|e| format!("The settings could not be saved: {e}"))?;
        *current = changed;
    }
    if !on {
        app.updates.drop_beta();
    }
    updates::check(&handle).await
}
