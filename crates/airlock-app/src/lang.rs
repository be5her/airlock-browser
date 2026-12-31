//! The language of the app. The windows translate themselves, also what they get from here;
//! this is for what the system shows: the tray, titles and dialogs for files.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::settings::Settings;
use crate::{APPROVALS, App};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Lang {
    En,
    Ar,
}

static SYSTEM: LazyLock<Lang> = LazyLock::new(|| {
    // The first one there is a translation for would be wrong for somebody who reads English
    // and only has Arabic as a second language.
    sys_locale::get_locale().map_or(Lang::En, |l| Lang::of_locale(&l))
});

impl Lang {
    fn of_locale(name: &str) -> Self {
        match name.split(['-', '_', '.']).next() {
            Some(l) if l.eq_ignore_ascii_case("ar") => Self::Ar,
            _ => Self::En,
        }
    }

    /// What the user has chosen, or else the language of the system.
    pub fn of(s: &Settings) -> Self {
        s.language.unwrap_or(*SYSTEM)
    }

    pub fn pick<T>(self, en: T, ar: T) -> T {
        match self {
            Self::En => en,
            Self::Ar => ar,
        }
    }

    /// How a model is told about it. It writes English without being told.
    pub fn for_models(self) -> Option<&'static str> {
        self.pick(None, Some("Arabic"))
    }
}

/// The form of an Arabic noun for `n`: for one, two, a few and many.
pub fn ar_count(n: usize, forms: [&str; 4]) -> String {
    let form = match (n, n % 100) {
        (1, _) => forms[0],
        (2, _) => forms[1],
        (_, 3..=10) => forms[2],
        _ => forms[3],
    };
    form.replace("{n}", &n.to_string())
}

pub fn asks_title(l: Lang) -> &'static str {
    l.pick("Airlock needs your answer", "يحتاج Airlock إلى إجابتك")
}

#[tauri::command]
pub fn language(app: State<'_, App>) -> Lang {
    app.lang()
}

/// Changes it at once, everywhere. `None` follows the system.
#[tauri::command]
pub fn set_language(
    handle: AppHandle,
    app: State<'_, App>,
    language: Option<Lang>,
) -> Result<Lang, String> {
    app.change_settings(|s| s.language = language)?;
    let now = app.lang();
    app.tasks.speak(now.for_models());
    if let Some(w) = handle.get_webview_window(APPROVALS) {
        let _ = w.set_title(asks_title(now));
    }
    // The tray looks by itself.
    let _ = handle.emit("language", ());
    Ok(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_is_known_by_its_first_part() {
        for l in ["ar", "ar-SA", "AR_eg.UTF-8"] {
            assert_eq!(Lang::of_locale(l), Lang::Ar, "{l}");
        }
        for l in ["", "C", "en-US", "arn-CL", "de-AR"] {
            assert_eq!(Lang::of_locale(l), Lang::En, "{l}");
        }
    }

    #[test]
    fn arabic_numbers_choose_their_noun() {
        let forms = ["one", "two", "{n} few", "{n} many"];
        for (n, want) in [
            (1, "one"),
            (2, "two"),
            (3, "3 few"),
            (10, "10 few"),
            (11, "11 many"),
            (102, "102 many"),
            (103, "103 few"),
        ] {
            assert_eq!(ar_count(n, forms), want);
        }
    }
}
