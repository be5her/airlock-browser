//! A quiet note in the corner of the screen when a task is done or cannot go on. It is a
//! window of Airlock and not a notification of the system, since those are written to disk.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use airlock_agent::{Halt, State, Status};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State as Managed};

use crate::{App, MAIN, NOTICE, Shown};

/// How long it stays, unless the mouse is on it.
const STAYS: Duration = Duration::from_secs(9);
/// Distance to the edges of the screen.
const MARGIN: f64 = 16.0;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    Finished,
    /// It has written something and waits.
    Wrote,
    Stopped,
}

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    task: String,
    name: String,
    kind: Kind,
    /// What the agent has written last, or why it stopped.
    text: String,
}

/// The number of the note that is shown, so that an old one does not hide a new one.
static SHOWN: AtomicU64 = AtomicU64::new(0);

pub fn show(app: &AppHandle, t: &Status) {
    // Who looks at Airlock sees it there.
    let looking = app
        .get_webview_window(MAIN)
        .is_some_and(|w| w.is_focused().unwrap_or(false));
    if looking {
        return;
    }
    let state = app.state::<App>();
    let last = || state.tasks.last_report(&t.head.id).unwrap_or_default();
    let (kind, text) = match &t.head.state {
        State::Finished => (Kind::Finished, last()),
        State::Idle => (Kind::Wrote, last()),
        State::Stopped { halt } => {
            let why = match halt {
                Halt::Provider { name, .. } => format!("{name} does not answer as it should."),
                Halt::Browser { message, .. } => message.clone(),
                Halt::Long => "It has worked for a long time. Shall it go on?".into(),
            };
            (Kind::Stopped, why)
        }
        State::Working | State::Ended { .. } => return,
    };
    *state.note.lock() = Some(Note {
        task: t.head.id.clone(),
        name: t.head.name.clone(),
        kind,
        text: text.chars().take(400).collect(),
    });
    let mine = SHOWN.fetch_add(1, Ordering::SeqCst) + 1;
    let Some(w) = app.get_webview_window(NOTICE) else {
        return;
    };
    let _ = w.emit_to(NOTICE, "noted", ());
    if let (Ok(Some(m)), Ok(size)) = (w.primary_monitor(), w.outer_size()) {
        let area = m.work_area();
        let gap = (MARGIN * m.scale_factor()) as i32;
        let at = |start: i32, all: u32, own: u32| start + all as i32 - own as i32 - gap;
        let _ = w.set_position(PhysicalPosition::new(
            at(area.position.x, area.size.width, size.width),
            at(area.position.y, area.size.height, size.height),
        ));
    }
    crate::show_aside(&w, true);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(STAYS).await;
            if SHOWN.load(Ordering::SeqCst) != mine {
                return;
            }
            let Some(w) = app.get_webview_window(NOTICE) else {
                return;
            };
            if !under_mouse(&w) {
                return hide(&app);
            }
        }
    });
}

fn under_mouse(w: &tauri::WebviewWindow) -> bool {
    let (Ok(m), Ok(at), Ok(size)) = (w.cursor_position(), w.outer_position(), w.outer_size())
    else {
        return false;
    };
    let within = |v: f64, start: i32, long: u32| (0.0..long as f64).contains(&(v - start as f64));
    within(m.x, at.x, size.width) && within(m.y, at.y, size.height)
}

fn hide(app: &AppHandle) {
    app.state::<App>().note.lock().take();
    if let Some(w) = app.get_webview_window(NOTICE) {
        crate::show_aside(&w, false);
    }
}

/// What the note says.
#[tauri::command]
pub fn note(app: Managed<'_, App>) -> Option<Note> {
    app.note.lock().clone()
}

/// Closes the note, and opens the task it is about if the user wants to see that.
#[tauri::command]
pub fn close_note(handle: AppHandle, app: Managed<'_, App>, open: bool) {
    let note = app.note.lock().take();
    hide(&handle);
    if let Some(n) = note.filter(|_| open) {
        *app.shown.lock() = Some(Shown::Task { id: n.task });
        crate::show_main(&handle);
    }
}
