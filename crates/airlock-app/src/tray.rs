//! The icon beside the clock. It shows whether agents work or wait for the user, and its
//! menu leads to each of them.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use airlock_agent::{State, Status};
use airlock_core::approvals::Pending;
use airlock_core::{Kind, Pause, SessionInfo};
use tauri::image::Image;
use tauri::menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::lang::{Lang, ar_count};
use crate::{App, Shown, show_main};

const ID: &str = "tray";
/// Sessions in the menu. The window has the others.
const MOST: usize = 10;
/// Keeps a sign at the end of an Arabic text at its end, since menus run from left to right.
const RTL: char = '\u{200f}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Face {
    Idle,
    Work,
    /// A question waits.
    Ask,
    /// The user steers.
    You,
}

/// All that the icon and its menu show.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    lang: Lang,
    face: Face,
    /// For a light taskbar.
    dark: bool,
    questions: usize,
    /// Id and text of each session.
    rows: Vec<(String, String)>,
    more: usize,
    /// Whether all agents are paused, if there are any.
    paused: Option<bool>,
    locks: bool,
}

/// Text from agents and websites, as one line of a menu.
fn line(text: &str, most: usize) -> String {
    let unseen = |c: &char| {
        c.is_control()
            || matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
    };
    let mut t: String = text.chars().filter(|c| !unseen(c)).take(most).collect();
    if text.chars().count() > most {
        t.push('…');
    }
    // One alone would underline the letter behind it.
    t.replace('&', "&&")
}

fn asks(k: Option<Kind>, lang: Lang) -> &'static str {
    let (en, ar) = match k {
        Some(Kind::Payment) => ("asks to pay", "يطلب الدفع"),
        Some(Kind::Delete) => ("asks to delete", "يطلب الحذف"),
        Some(Kind::Send) => ("asks to send", "يطلب الإرسال"),
        Some(Kind::Upload) => ("asks to upload", "يطلب رفع ملف"),
        Some(Kind::Handoff) => ("needs your help", "يحتاج إلى مساعدتك"),
        Some(Kind::SignOut) => ("asks to sign out", "يطلب تسجيل الخروج"),
        Some(Kind::Security | Kind::Grant | Kind::Change) | None => {
            ("asks to change something", "يطلب تغيير شيء")
        }
    };
    lang.pick(en, ar)
}

fn row(
    s: &SessionInfo,
    asked: Option<&Pending>,
    task: Option<&Status>,
    lang: Lang,
) -> (String, String) {
    let name = match task {
        Some(t) => &t.head.name,
        None if s.goal.is_empty() => lang.pick("A session without a goal", "جلسة بلا هدف"),
        None => &s.goal,
    };
    let stopped = matches!(task.map(|t| &t.head.state), Some(State::Stopped { .. }));
    let waits = matches!(task.map(|t| &t.head.state), Some(State::Idle));
    let state = match asked {
        Some(p) => asks(p.question.kind, lang),
        None if s.user => lang.pick("you steer", "أنت تتحكم"),
        None if stopped => lang.pick("stopped", "متوقف"),
        None if s.paused => lang.pick("paused", "متوقف مؤقتًا"),
        None if waits => lang.pick("waits for you", "ينتظرك"),
        None if task.is_none() && s.idle_seconds >= 60 => lang.pick("idle", "خامل"),
        None => lang.pick("working", "يعمل"),
    };
    (
        format!("s:{}", s.id),
        format!("{} · {state}", line(name, 60)),
    )
}

fn look(
    questions: &[Pending],
    sessions: &[SessionInfo],
    tasks: &[Status],
    locks: bool,
    lang: Lang,
) -> Look {
    let task = |s: &SessionInfo| tasks.iter().find(|t| Some(&t.head.id) == s.task.as_ref());
    let mut rows: Vec<_> = sessions
        .iter()
        .map(|s| {
            let asked = questions.iter().find(|p| p.question.session == s.id);
            row(s, asked, task(s), lang)
        })
        .collect();
    let works = |s: &&SessionInfo| {
        let busy = task(s).map_or(s.idle_seconds < 60, |t| {
            matches!(t.head.state, State::Working)
        });
        busy && !s.paused
    };
    let face = match () {
        () if sessions.iter().any(|s| s.user) => Face::You,
        () if !questions.is_empty() => Face::Ask,
        () if sessions.iter().any(|s| works(&s)) => Face::Work,
        () => Face::Idle,
    };
    let more = rows.len().saturating_sub(MOST);
    rows.truncate(MOST);
    Look {
        lang,
        face,
        dark: light_taskbar(),
        questions: questions.len(),
        more,
        paused: (!sessions.is_empty()).then(|| sessions.iter().all(|s| s.paused)),
        rows,
        locks,
    }
}

/// Whether the taskbar is light, so that a white icon would not show.
fn light_taskbar() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
        };
        use windows_sys::w;
        let (mut value, mut size) = (0u32, 4u32);
        // SAFETY: both pointers are to variables of the size that is given.
        let done = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("SystemUsesLightTheme"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut value).cast(),
                &raw mut size,
            )
        };
        done == 0 && value == 1
    }
    #[cfg(not(windows))]
    false
}

fn icon(face: Face, dark: bool) -> Image<'static> {
    match (face, dark) {
        (Face::Idle, false) => tauri::include_image!("icons/tray/idle.png"),
        (Face::Idle, true) => tauri::include_image!("icons/tray/idle-dark.png"),
        (Face::Work, false) => tauri::include_image!("icons/tray/work.png"),
        (Face::Work, true) => tauri::include_image!("icons/tray/work-dark.png"),
        (Face::Ask, _) => tauri::include_image!("icons/tray/ask.png"),
        (Face::You, _) => tauri::include_image!("icons/tray/you.png"),
    }
}

fn count(n: usize, lang: Lang) -> String {
    match (lang, n) {
        (Lang::Ar, n) => ar_count(
            n,
            [
                "سؤال واحد ينتظر",
                "سؤالان ينتظران",
                "{n} أسئلة تنتظر",
                "{n} سؤالًا ينتظر",
            ],
        ),
        (_, 1) => "1 question waits".into(),
        (_, n) => format!("{n} questions wait"),
    }
}

fn tip(l: &Look) -> String {
    match (l.questions, l.face) {
        (0, Face::You) => {
            let text = l
                .lang
                .pick("Airlock: you are steering", "Airlock: أنت تتحكم");
            text.into()
        }
        (0, Face::Work) => {
            let text = l
                .lang
                .pick("Airlock: agents are working", "Airlock: الوكلاء يعملون");
            text.into()
        }
        (0, _) => "Airlock".into(),
        (n, _) => format!("Airlock: {}", count(n, l.lang)),
    }
}

/// What the menu ends with: closing Airlock closes the sessions too.
fn quit_text(sessions: usize, lang: Lang) -> String {
    match (lang, sessions) {
        (Lang::En, 0) => "Quit".into(),
        (Lang::En, 1) => "Quit (ends 1 session)".into(),
        (Lang::En, n) => format!("Quit (ends {n} sessions)"),
        (Lang::Ar, 0) => "إنهاء Airlock".into(),
        (Lang::Ar, n) => {
            let forms = ["جلسة واحدة", "جلستين", "{n} جلسات", "{n} جلسة"];
            format!("إنهاء (يغلق {}){RTL}", ar_count(n, forms))
        }
    }
}

fn menu(app: &AppHandle, l: &Look) -> tauri::Result<Menu<Wry>> {
    let item = |id: &str, text: &str, on: bool| MenuItem::with_id(app, id, text, on, None::<&str>);
    let line = || PredefinedMenuItem::separator(app);
    let t = |en: &'static str, ar: &'static str| l.lang.pick(en, ar);
    let mut all: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    if l.questions > 0 {
        let text = count(l.questions, l.lang);
        let text = l
            .lang
            .pick(format!("{text}: answer"), format!("{text}: أجب"));
        all.push(Box::new(item("questions", &text, true)?));
        all.push(Box::new(line()?));
    }
    if l.rows.is_empty() {
        all.push(Box::new(item(
            "none",
            t("No agent is working", "لا يوجد وكيل يعمل"),
            false,
        )?));
    }
    for (id, text) in &l.rows {
        all.push(Box::new(item(id, text, true)?));
    }
    if l.more > 0 {
        let text = l
            .lang
            .pick(format!("{} more", l.more), format!("{} أخرى", l.more));
        all.push(Box::new(item("open", &text, true)?));
    }
    all.push(Box::new(line()?));
    all.push(Box::new(item(
        "new",
        t("New task…", "مهمة جديدة…\u{200f}"),
        true,
    )?));
    match l.paused {
        Some(true) => {
            let text = t("Let all agents go on", "السماح لكل الوكلاء بالمتابعة");
            all.push(Box::new(item("go-on", text, true)?));
        }
        Some(false) => {
            let text = t("Pause all agents", "إيقاف كل الوكلاء مؤقتًا");
            all.push(Box::new(item("pause", text, true)?));
        }
        None => {}
    }
    all.push(Box::new(line()?));
    all.push(Box::new(item(
        "open",
        t("Open Airlock", "فتح Airlock"),
        true,
    )?));
    all.push(Box::new(item("lock", t("Lock now", "القفل الآن"), l.locks)?));
    let ends = quit_text(l.rows.len() + l.more, l.lang);
    all.push(Box::new(item("quit", &ends, true)?));
    let all: Vec<_> = all.iter().map(|i| &**i).collect();
    Menu::with_items(app, &all)
}

pub fn build(app: &AppHandle, lang: Lang) -> tauri::Result<()> {
    let first = look(&[], &[], &[], false, lang);
    TrayIconBuilder::with_id(ID)
        .tooltip("Airlock")
        .icon(icon(first.face, first.dark))
        .menu(&menu(app, &first)?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| chosen(app, e.id().as_ref()))
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                show_main(tray.app_handle());
            }
        })
        .build(app)
        .map(drop)
}

fn chosen(app: &AppHandle, id: &str) {
    let show = |s: Shown| {
        *app.state::<App>().shown.lock() = Some(s);
        show_main(app);
    };
    let page = |name: &str| show(Shown::Page { name: name.into() });
    match id {
        "open" => show_main(app),
        "questions" => page("questions"),
        "new" => page("start"),
        "pause" | "go-on" => {
            let (app, pause) = (app.clone(), id == "pause");
            tauri::async_runtime::spawn(async move { pause_all(&app, pause).await });
        }
        "lock" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = crate::lock(&app).await;
            });
        }
        "quit" => crate::quit(app),
        id => {
            if let Some(s) = id.strip_prefix("s:") {
                show(Shown::Session { id: s.into() });
            }
        }
    }
}

/// Lets every agent wait, or go on: those of the tasks in the app and those from outside.
async fn pause_all(app: &AppHandle, pause: bool) {
    let state = app.state::<App>();
    for t in state.tasks.list().iter().filter(|t| t.live) {
        state.tasks.pause(&t.head.id, pause);
    }
    for s in state.engine().sessions().await {
        if s.info().task.is_none() {
            s.set_pause(if pause { Pause::Hold } else { Pause::Off });
        }
    }
    crate::changed(app);
}

/// Keeps the icon and its menu up to date.
pub async fn watch(app: AppHandle) {
    let state = app.state::<App>();
    let mut questions = state.approvals.changes();
    let mut tasks = state.tasks.changed();
    let mut shown: Option<Look> = None;
    // One that is open may not go away under the mouse.
    let mut menus = VecDeque::new();
    loop {
        questions.mark_unchanged();
        tasks.mark_unchanged();
        let mut sessions: Vec<_> = state.engine().sessions().await;
        let mut sessions: Vec<_> = sessions.drain(..).map(|s| s.info()).collect();
        sessions.sort_by_key(|s| s.started);
        let locks = state.locks.load(Ordering::Relaxed);
        let new = look(
            &state.approvals.pending(),
            &sessions,
            &state.tasks.list(),
            locks,
            state.lang(),
        );
        // Only when it changes: this runs on the main thread and waits for the taskbar, so
        // a busy taskbar would keep the windows from loading.
        if shown.as_ref() != Some(&new)
            && let Some(t) = app.tray_by_id(ID)
        {
            let start = Instant::now();
            let old = shown.replace(new.clone());
            let tips = tip(&new);
            if old.as_ref().map(tip).as_ref() != Some(&tips) {
                let _ = t.set_tooltip(Some(&tips));
            }
            if old.as_ref().map(|o| (o.face, o.dark)) != Some((new.face, new.dark)) {
                let _ = t.set_icon(Some(icon(new.face, new.dark)));
                #[cfg(target_os = "macos")]
                let _ = t.set_icon_as_template(matches!(new.face, Face::Idle | Face::Work));
            }
            if let Ok(m) = menu(&app, &new) {
                let _ = t.set_menu(Some(m.clone()));
                menus.push_back(m);
                if menus.len() > 3 {
                    menus.pop_front();
                }
            }
            if start.elapsed() > Duration::from_secs(1) {
                eprintln!("airlock: the taskbar took {:?} to answer", start.elapsed());
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Sessions of agents from outside come and go without a word.
        tokio::select! {
            _ = questions.changed() => {}
            _ = tasks.changed() => {}
            () = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airlock_core::approvals::Question;

    fn session(id: &str, goal: &str) -> SessionInfo {
        SessionInfo {
            id: id.into(),
            started: 0,
            account: None,
            goal: goal.into(),
            copy: false,
            tabs: vec![],
            user: false,
            busy: false,
            paused: false,
            agent: None,
            task: None,
            guard: None,
            idle_seconds: 0,
            dialog: None,
            wants_file: false,
        }
    }

    #[test]
    fn the_menu_says_who_waits_for_what() {
        let asked = [Pending {
            id: 1,
            asked: 0,
            waiting: true,
            left: None,
            question: Question {
                session: "b".into(),
                kind: Some(Kind::Payment),
                ..Default::default()
            },
        }];
        let mut all = vec![session("a", "Tea & \u{202e}cake\n"), session("b", "Shop")];
        let l = look(&asked, &all, &[], false, Lang::En);
        assert_eq!((l.face, l.paused), (Face::Ask, Some(false)));
        assert_eq!(l.rows[0].1, "Tea && cake · working");
        assert_eq!(l.rows[1], ("s:b".into(), "Shop · asks to pay".into()));
        assert_eq!(tip(&l), "Airlock: 1 question waits");

        let ar = look(&asked, &all, &[], false, Lang::Ar);
        assert_eq!(ar.rows[1].1, "Shop · يطلب الدفع");
        assert_eq!(tip(&ar), "Airlock: سؤال واحد ينتظر");
        assert_eq!(quit_text(0, Lang::En), "Quit");
        assert_eq!(quit_text(3, Lang::Ar), "إنهاء (يغلق 3 جلسات)\u{200f}");

        all[0].user = true;
        assert_eq!(look(&[], &all, &[], false, Lang::En).face, Face::You);
        for s in &mut all {
            (s.user, s.paused) = (false, true);
        }
        let l = look(&[], &all, &[], false, Lang::En);
        assert_eq!((l.face, l.paused), (Face::Idle, Some(true)));
        let many: Vec<_> = (0..14).map(|i| session(&i.to_string(), "x")).collect();
        let l = look(&[], &many, &[], false, Lang::En);
        assert_eq!((l.rows.len(), l.more, l.face), (10, 4, Face::Work));
        assert_eq!(look(&[], &[], &[], false, Lang::En).paused, None);
    }
}
