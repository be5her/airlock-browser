//! The Airlock desktop app: runs the engine that agents connect to, asks the user
//! about sensitive steps, and lets them watch and take over.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod commands;
mod settings;

use std::sync::Arc;
use std::time::Duration;

use airlock_core::approvals::Approvals;
use airlock_core::{Engine, Finish, data_dir, link};
use parking_lot::Mutex;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, UserAttentionType, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use settings::Settings;

struct SigningIn {
    name: String,
    finish: Option<oneshot::Sender<Finish>>,
}

struct App {
    engine: Arc<Engine>,
    approvals: Arc<Approvals>,
    settings: Mutex<Settings>,
    /// The settings the engine was built with.
    applied: Settings,
    problems: Mutex<Vec<String>>,
    signing_in: Mutex<Option<SigningIn>>,
    /// Session the main window should open.
    shown: Mutex<Option<String>>,
    /// Whatever sends pictures to the main window.
    watching: Mutex<Option<AbortHandle>>,
    _host: Option<link::Host>,
}

impl App {
    fn watch(&self, task: Option<AbortHandle>) {
        if let Some(old) = std::mem::replace(&mut *self.watching.lock(), task) {
            old.abort();
        }
    }
}

const MAIN: &str = "main";
const APPROVALS: &str = "approvals";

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
    setup(b).build()
}

fn show_main(app: &AppHandle) {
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
                let _ = w.hide();
            } else if last > newest && !w.is_visible().unwrap_or(false) {
                let _ = w.center();
                // Its buttons stay off for a moment, in case the user was typing.
                let _ = w.emit("asked", ());
                let _ = w.show();
                let _ = w.request_user_attention(Some(UserAttentionType::Critical));
            }
            newest = newest.max(last);
        }
        if let Some(t) = app.tray_by_id("tray") {
            let _ = t.set_tooltip(Some(match open.len() {
                0 => "Airlock".to_string(),
                1 => "Airlock: 1 question".to_string(),
                n => format!("Airlock: {n} questions"),
            }));
        }
        if state.approvals.take_locked_out() {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || show_main(&handle));
        }
        let _ = app.emit("changed", ());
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
        app.state::<App>().engine.shutdown().await;
        app.exit(0);
    });
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("open", "Open Airlock")?,
            &item("lock", "Lock accounts")?,
            &item("quit", "Quit")?,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id("tray")
        .tooltip("Airlock")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => show_main(app),
            "lock" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = app.state::<App>().engine.lock_vault().await;
                    let _ = app.emit("changed", ());
                });
            }
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(i) = app.default_window_icon() {
        tray = tray.icon(i.clone());
    }
    tray.build(app).map(drop)
}

fn setup(app: &AppHandle, background: bool) -> Result<(), Box<dyn std::error::Error>> {
    let dir = data_dir();
    let (settings, problem) = Settings::load(&dir);
    let mut problems: Vec<_> = problem.into_iter().collect();
    // Both need the runtime.
    let (engine, host) = tauri::async_runtime::block_on(async {
        let engine = Engine::new(settings.engine());
        let host = link::host(engine.clone(), &dir);
        (engine, host)
    });
    let host = host
        .inspect_err(|e| problems.push(format!("Agents cannot connect: {e}")))
        .ok();
    app.manage(App {
        approvals: engine.config().approvals.clone(),
        engine: engine.clone(),
        settings: Mutex::new(settings.clone()),
        applied: settings,
        problems: Mutex::new(problems),
        signing_in: Mutex::default(),
        shown: Mutex::default(),
        watching: Mutex::default(),
        _host: host,
    });
    tray(app)?;
    // Made in advance, so that a question appears at once.
    window(app, APPROVALS, "approvals.html", |b| {
        b.title("Airlock needs your answer")
            .inner_size(500.0, 680.0)
            .min_inner_size(420.0, 480.0)
            .always_on_top(true)
            .visible(false)
            .focused(false)
    })?;
    tauri::async_runtime::spawn(ask(app.clone()));
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = engine.warm_up().await {
            let text = format!("The browser did not start: {}", e.message);
            handle.state::<App>().problems.lock().push(text);
            let _ = handle.emit("changed", ());
        }
    });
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
                .unwrap_or_else(|_| "warn".into()),
        )
        .init();
    let is_background = |args: &[String]| args.iter().any(|a| a == "--background");
    let background = is_background(&std::env::args().collect::<Vec<_>>());
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(
            move |app, args, _dir| {
                if !is_background(&args) {
                    show_main(app);
                }
            },
        ))
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| setup(app.handle(), background))
        .on_window_event(|w, e| match (w.label(), e) {
            // The questions stay open; the main window lists them too.
            (APPROVALS, WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                let _ = w.hide();
            }
            (MAIN, WindowEvent::Destroyed) => {
                let app = w.app_handle().clone();
                app.state::<App>().watch(None);
                // Nobody can steer without the window, so agents may go on.
                tauri::async_runtime::spawn(async move {
                    for s in app.state::<App>().engine.sessions().await {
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
            commands::add_account,
            commands::sign_in,
            commands::finish_sign_in,
            commands::set_sites,
            commands::set_guard,
            commands::undo_account,
            commands::remove_account,
            commands::unlock,
            commands::lock,
            commands::set_passphrase,
            commands::save_settings,
            commands::restart,
        ])
        .build(tauri::generate_context!())
        .expect("the app can start");
    app.run(|_, e| {
        // Without windows it keeps running in the tray.
        if let RunEvent::ExitRequested {
            api, code: None, ..
        } = e
        {
            api.prevent_exit();
        }
    });
}
