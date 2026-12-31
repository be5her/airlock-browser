//! The Airlock desktop app: runs the engine that agents connect to, asks the user
//! about sensitive steps, and lets them watch and take over.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod commands;
mod lang;
mod notice;
mod settings;
mod tasks;
mod tray;
mod updates;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use airlock_agent::Tasks;
use airlock_core::approvals::Approvals;
use airlock_core::vault::Vault;
use airlock_core::{Engine, EngineConfig, Finish, data_dir, link};
use parking_lot::Mutex;
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, UserAttentionType, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use lang::Lang;
use settings::Settings;

struct SigningIn {
    name: String,
    finish: Option<oneshot::Sender<Finish>>,
}

/// The engine and what lets agents reach it.
struct Running {
    engine: Arc<Engine>,
    /// The settings the engine was built with.
    applied: Settings,
    host: Option<link::Host>,
}

/// What the main window should open.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
enum Shown {
    Session { id: String },
    Task { id: String },
    Page { name: String },
}

#[derive(Default)]
struct Problems {
    settings: Option<String>,
    link: Option<String>,
    browser: Option<String>,
}

struct App {
    running: Mutex<Running>,
    /// One change of engine at a time.
    replacing: tokio::sync::Mutex<()>,
    approvals: Arc<Approvals>,
    settings: Mutex<Settings>,
    problems: Mutex<Problems>,
    /// Only a vault with a passphrase can be locked.
    locks: AtomicBool,
    /// What the user has asked an agent in the app to do.
    tasks: Arc<Tasks>,
    /// Files that the user has picked for a task.
    attached: Mutex<HashSet<PathBuf>>,
    /// The note in the corner of the screen.
    note: Mutex<Option<notice::Note>>,
    signing_in: Mutex<Option<SigningIn>>,
    shown: Mutex<Option<Shown>>,
    /// Whatever sends pictures to the main window, by the number of its channel.
    watching: Mutex<Option<(u32, AbortHandle)>>,
    updates: updates::Updates,
}

impl App {
    fn engine(&self) -> Arc<Engine> {
        self.running.lock().engine.clone()
    }

    fn lang(&self) -> Lang {
        Lang::of(&self.settings.lock())
    }

    /// Changes the settings if they can be saved.
    fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let mut current = self.settings.lock();
        let mut changed = current.clone();
        change(&mut changed);
        changed
            .save(&data_dir())
            .map_err(|e| format!("The settings could not be saved: {e}"))?;
        *current = changed;
        Ok(())
    }

    fn watch(&self, task: Option<(u32, AbortHandle)>) {
        if let Some((_, old)) = std::mem::replace(&mut *self.watching.lock(), task) {
            old.abort();
        }
    }
}

struct Start {
    /// The event loop runs. What is sent to it earlier can get lost.
    running: bool,
    /// The main window was asked for before that.
    show_main: bool,
}

static START: Mutex<Start> = Mutex::new(Start {
    running: false,
    show_main: false,
});

const MAIN: &str = "main";
const APPROVALS: &str = "approvals";
const NOTICE: &str = "notice";

/// Tells the windows to look again.
fn changed(app: &AppHandle) {
    let _ = app.emit("changed", ());
}

fn window(
    app: &AppHandle,
    label: &str,
    page: &str,
    setup: impl FnOnce(
        WebviewWindowBuilder<'_, tauri::Wry, AppHandle>,
    ) -> WebviewWindowBuilder<'_, tauri::Wry, AppHandle>,
) -> tauri::Result<WebviewWindow> {
    let b = WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        // Nothing the windows show may end up on disk.
        .incognito(true)
        .on_navigation(|u| u.scheme() == "tauri" || u.host_str() == Some("tauri.localhost"));
    // Airlock draws the title bar itself, because it also shows who has control. On macOS the
    // buttons of the system stay, on top of it.
    #[cfg(target_os = "macos")]
    let b = b
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    #[cfg(not(target_os = "macos"))]
    let b = b.decorations(false);
    setup(b).build()
}

/// Shows the main window, soon. Not at once: callers may be inside a message from another
/// program or from a page, where making a window hangs the app on Windows.
fn show_main(app: &AppHandle) {
    {
        let mut start = START.lock();
        if !start.running {
            start.show_main = true;
            return;
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || open_main(&handle));
    });
}

fn open_main(app: &AppHandle) {
    let w = match app.get_webview_window(MAIN) {
        Some(w) => w,
        None => {
            let made = window(app, MAIN, "index.html", |b| {
                b.title("Airlock")
                    .inner_size(1180.0, 800.0)
                    .min_inner_size(760.0, 520.0)
                    .center()
            });
            match made {
                Ok(w) => w,
                Err(e) => return eprintln!("airlock: no window: {e}"),
            }
        }
    };
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    let _ = app.emit("changed", ());
}

/// Builds an engine from `settings` and lets agents connect to it. Needs the runtime.
fn start(
    settings: Settings,
    build: impl FnOnce(EngineConfig) -> Arc<Engine>,
) -> (Running, Option<String>) {
    let engine = build(settings.engine());
    let host = link::host(engine.clone(), &data_dir());
    let problem = host.as_ref().err();
    let problem = problem.map(|e| format!("Agents cannot connect: {e}"));
    let running = Running {
        engine,
        applied: settings,
        host: host.ok(),
    };
    (running, problem)
}

/// Starts the browser before it is needed.
fn warm_up(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<App>();
        let started = state.engine().warm_up().await;
        state.problems.lock().browser = started
            .err()
            .map(|e| format!("The browser did not start: {}", e.message));
        let _ = app.emit("changed", ());
    });
}

/// Applies the saved settings. Ends the open sessions.
async fn replace_engine(app: &AppHandle) {
    let state = app.state::<App>();
    let _one = state.replacing.lock().await;
    let old = {
        let mut r = state.running.lock();
        // Nobody may connect to the old engine any more.
        r.host = None;
        r.engine.clone()
    };
    // Tasks go on with the new one.
    state.tasks.hold();
    old.shutdown().await;
    let settings = state.settings.lock().clone();
    let (running, problem) = start(settings, |cfg| old.rebuilt(cfg));
    state.tasks.use_engine(running.engine.clone());
    *state.running.lock() = running;
    state.problems.lock().link = problem;
    warm_up(app);
}

/// Forgets the key of the vault. Tasks end before that, since they need it to be saved.
async fn lock(app: &AppHandle) -> airlock_core::Result<()> {
    let state = app.state::<App>();
    state.tasks.end_all("Airlock was locked").await;
    state.tasks.put_away(None);
    let done = state.engine().lock_vault().await;
    changed(app);
    done
}

/// Offers to lock the accounts if that is possible.
async fn update_lock_item(app: &AppHandle) {
    let state = app.state::<App>();
    let dir = state.engine().config().vault.dir.clone();
    let locks = tokio::task::spawn_blocking(move || Vault::is_locked(&dir)).await;
    let locks = matches!(locks, Ok(Ok(true)));
    state.locks.store(locks, Ordering::Relaxed);
}

/// Shows or hides a window without taking the keyboard from whatever the user is
/// typing into.
fn show_aside(w: &WebviewWindow, on: bool) {
    #[cfg(windows)]
    if let Ok(h) = w.hwnd() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SW_HIDE, SW_SHOWNOACTIVATE, ShowWindowAsync,
        };
        // SAFETY: takes any handle, and only fails for one that is gone.
        unsafe { ShowWindowAsync(h.0 as _, if on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }
    #[cfg(not(windows))]
    let _ = if on { w.show() } else { w.hide() };
}

/// Shows the approvals window whenever a question arrives, and hides it when none is
/// left. The questions count as answerable for as long as this runs.
async fn ask(app: AppHandle) {
    let state = app.state::<App>();
    let mut listener = state.approvals.listen();
    let mut newest = 0;
    loop {
        listener.changed.mark_unchanged();
        let open = state.approvals.pending();
        if let Some(w) = app.get_webview_window(APPROVALS) {
            let last = open.last().map_or(0, |p| p.id);
            if open.is_empty() {
                show_aside(&w, false);
            } else if last > newest && !w.is_visible().unwrap_or(false) {
                let _ = w.center();
                // Its buttons stay off for a moment, in case the user was typing.
                let _ = w.emit_to(APPROVALS, "asked", ());
                show_aside(&w, true);
                let _ = w.request_user_attention(Some(UserAttentionType::Critical));
            }
            newest = newest.max(last);
        }
        if state.approvals.take_locked_out() {
            show_main(&app);
        }
        let _ = app.emit("changed", ());
        // Many changes at once are one for the windows.
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Questions also run out by themselves.
        tokio::select! {
            _ = listener.changed.changed() => {}
            _ = tokio::time::sleep(Duration::from_secs(20)) => {}
        }
    }
}

fn quit(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Saves the open accounts.
        let state = app.state::<App>();
        let _last = state.replacing.lock().await;
        state.tasks.end_all("Airlock was closed").await;
        state.engine().shutdown().await;
        updates::install_on_quit(&app).await;
        app.exit(0);
    });
}

fn setup(app: &AppHandle, background: bool) -> Result<(), Box<dyn std::error::Error>> {
    let (settings, problem) = Settings::load(&data_dir());
    let first = settings.clone();
    let (running, link) = tauri::async_runtime::block_on(async { start(first, Engine::new) });
    let lang = Lang::of(&settings);
    tray::build(app, lang)?;
    let tasks = Tasks::new(running.engine.clone());
    tasks.speak(lang.for_models());
    app.manage(App {
        tasks,
        attached: Mutex::default(),
        note: Mutex::default(),
        approvals: running.engine.config().approvals.clone(),
        running: Mutex::new(running),
        replacing: Default::default(),
        settings: Mutex::new(settings),
        problems: Mutex::new(Problems {
            settings: problem,
            link,
            browser: None,
        }),
        locks: AtomicBool::new(false),
        signing_in: Mutex::default(),
        shown: Mutex::default(),
        watching: Mutex::default(),
        updates: updates::Updates::new(app),
    });
    // Made in advance, so that a question appears at once.
    window(app, APPROVALS, "approvals.html", |b| {
        b.title(lang::asks_title(lang))
            .inner_size(500.0, 680.0)
            .min_inner_size(420.0, 480.0)
            .always_on_top(true)
            .visible(false)
            .focused(false)
    })?;
    window(app, NOTICE, "notice.html", |b| {
        b.title("Airlock")
            .inner_size(380.0, 148.0)
            .resizable(false)
            .decorations(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .visible(false)
            .focused(false)
    })?;
    tauri::async_runtime::spawn(ask(app.clone()));
    tauri::async_runtime::spawn(tray::watch(app.clone()));
    tauri::async_runtime::spawn(tasks::watch(app.clone()));
    let handle = app.clone();
    tauri::async_runtime::spawn(async move { update_lock_item(&handle).await });
    warm_up(app);
    tauri::async_runtime::spawn(updates::watch(app.clone()));
    if !background {
        show_main(app);
    }
    Ok(())
}

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("AIRLOCK_LOG")
                .unwrap_or_else(|_| "warn".into())
                // It reads the page all the time, and is only for measuring.
                .add_directive("airlock::probe=off".parse().expect("a directive")),
        )
        .init();
    let is_background = |args: &[String]| args.iter().any(|a| a == "--background");
    let args: Vec<_> = std::env::args().collect();
    // After an update the user has just asked for, the window comes back.
    let background = is_background(&args) && !args.iter().any(|a| a == updates::UPDATED);
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(
            move |app, args, _dir| {
                if !is_background(&args) {
                    show_main(app);
                }
            },
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| setup(app.handle(), background))
        .on_window_event(|w, e| match (w.label(), e) {
            // The questions stay open; the main window lists them too.
            (APPROVALS, WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                if let Some(w) = w.get_webview_window(APPROVALS) {
                    show_aside(&w, false);
                }
                // It must not come back with buttons that are ready to be pressed.
                let _ = w.emit_to(APPROVALS, "hidden", ());
            }
            (MAIN, WindowEvent::Destroyed) => {
                let app = w.app_handle().clone();
                app.state::<App>().watch(None);
                // Nobody can steer without the window, so agents may go on.
                tauri::async_runtime::spawn(async move {
                    for s in app.state::<App>().engine().sessions().await {
                        s.give_back();
                    }
                });
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::overview,
            commands::pending,
            commands::picture,
            commands::answer,
            commands::show_session,
            commands::take_shown,
            commands::watch_session,
            commands::unwatch,
            commands::take_over,
            commands::give_back,
            commands::send_input,
            commands::choose_files,
            commands::close_session,
            commands::pause_session,
            commands::session_entries,
            commands::add_account,
            commands::sign_in,
            commands::finish_sign_in,
            commands::set_sites,
            commands::set_guard,
            commands::set_login,
            commands::forget_login,
            commands::history,
            commands::past_session,
            commands::past_picture,
            commands::history_digests,
            commands::search_history,
            commands::export_session,
            commands::check_history,
            commands::clear_history,
            commands::undo_account,
            commands::remove_account,
            commands::unlock,
            commands::lock,
            commands::set_passphrase,
            commands::save_settings,
            commands::apply_settings,
            commands::check_updates,
            commands::download_update,
            commands::install_update,
            commands::open_release,
            commands::set_beta_builds,
            lang::language,
            lang::set_language,
            tasks::tasks,
            tasks::task_view,
            tasks::past_tasks,
            tasks::attach_files,
            tasks::start_task,
            tasks::tell_task,
            tasks::pause_task,
            tasks::go_on_task,
            tasks::set_task_model,
            tasks::end_task,
            tasks::put_away,
            tasks::remove_task,
            tasks::providers,
            tasks::test_provider,
            tasks::save_provider,
            tasks::remove_provider,
            tasks::choose_models,
            tasks::open_provider_page,
            notice::note,
            notice::close_note,
        ])
        .build(tauri::generate_context!())
        .expect("the app can start");
    app.run(|app, e| {
        if let RunEvent::Ready = e {
            let wanted = {
                let mut start = START.lock();
                start.running = true;
                start.show_main
            };
            if wanted {
                show_main(app);
            }
        }
        // Without windows it keeps running in the tray.
        if let RunEvent::ExitRequested {
            api, code: None, ..
        } = e
        {
            api.prevent_exit();
        }
    });
}
