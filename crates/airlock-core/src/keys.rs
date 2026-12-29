//! Key names to the fields `Input.dispatchKeyEvent` wants.

use serde_json::{Value, json};

use crate::error::{Error, Result};

pub(crate) struct Chord {
    pub modifiers: u8,
    key: String,
    code: String,
    vk: u32,
    text: Option<String>,
}

const ALT: u8 = 1;
const CTRL: u8 = 2;
const META: u8 = 4;
const SHIFT: u8 = 8;

impl Chord {
    pub fn parse(s: &str) -> Result<Self> {
        let mut modifiers = 0;
        let mut rest = s.trim();
        // `Control++` is a legitimate chord, so split from the left.
        while let Some((m, tail)) = rest.split_once('+') {
            if tail.is_empty() {
                break;
            }
            modifiers |= match m.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => CTRL,
                "alt" | "option" => ALT,
                "shift" => SHIFT,
                "meta" | "cmd" | "command" | "win" => META,
                "ctrlorcmd" | "controlormeta" => {
                    if cfg!(target_os = "macos") {
                        META
                    } else {
                        CTRL
                    }
                }
                _ => return Err(Error::bad(format!("unknown modifier {m:?}"))),
            };
            rest = tail.trim();
        }
        let (key, code, vk, text) = named(rest).ok_or_else(|| {
            Error::bad(format!("unknown key {rest:?}"))
                .hint("use names like Enter, Tab, Escape, ArrowDown, PageDown, F5, a, or Control+a")
        })?;
        // The clipboard belongs to the user and is shared with every other app:
        // pasting could leak it into a page, copying would overwrite it.
        if modifiers & (CTRL | META) != 0 && matches!(vk, 0x43 | 0x56 | 0x58 | 0x2d)
            || modifiers & SHIFT != 0 && matches!(vk, 0x2d | 0x2e)
        {
            return Err(Error::bad("clipboard shortcuts are disabled")
                .hint("use the type action to enter text"));
        }
        let text = if modifiers & (CTRL | ALT | META) != 0 {
            None
        } else {
            text
        };
        Ok(Self {
            modifiers,
            key,
            code,
            vk,
            text,
        })
    }

    /// The key press that types `c`. Tabs and carriage returns would leave the field
    /// or submit it, so they are skipped.
    pub fn for_char(c: char) -> Option<Self> {
        match c {
            '\n' => Self::parse("Enter").ok(),
            ' ' => Self::parse("Space").ok(),
            c if c.is_whitespace() || c.is_control() => None,
            c => Self::parse(&c.to_string()).ok(),
        }
    }

    pub fn is(&self, key: &str) -> bool {
        self.key == key
    }

    pub fn shift(&self) -> bool {
        self.modifiers & SHIFT != 0
    }

    /// Whether Control or Command is held.
    pub fn command(&self) -> bool {
        self.modifiers & (CTRL | META) != 0
    }

    /// Whether it would put a character into a field.
    pub fn types_text(&self) -> bool {
        self.text.as_deref().is_some_and(|t| t != "\r")
    }

    pub fn events(&self) -> [Value; 2] {
        let mut down = json!({
            "type": if self.text.is_some() { "keyDown" } else { "rawKeyDown" },
            "modifiers": self.modifiers,
            "key": self.key,
            "code": self.code,
            "windowsVirtualKeyCode": self.vk,
        });
        if let Some(t) = &self.text {
            down["text"] = t.as_str().into();
        }
        if self.vk == 0x41 && self.modifiers & (CTRL | META) != 0 {
            down["commands"] = json!(["selectAll"]);
        }
        let up = json!({
            "type": "keyUp",
            "modifiers": self.modifiers,
            "key": self.key,
            "code": self.code,
            "windowsVirtualKeyCode": self.vk,
        });
        [down, up]
    }
}

type Named = (String, String, u32, Option<String>);

fn named(s: &str) -> Option<Named> {
    let fixed = |k: &str, c: &str, vk: u32, t: Option<&str>| {
        Some((k.to_string(), c.to_string(), vk, t.map(str::to_string)))
    };
    let lower = s.to_ascii_lowercase();
    match lower.as_str() {
        "enter" | "return" => return fixed("Enter", "Enter", 13, Some("\r")),
        "tab" => return fixed("Tab", "Tab", 9, None),
        "escape" | "esc" => return fixed("Escape", "Escape", 27, None),
        "backspace" => return fixed("Backspace", "Backspace", 8, None),
        "delete" | "del" => return fixed("Delete", "Delete", 46, None),
        "insert" => return fixed("Insert", "Insert", 45, None),
        "space" => return fixed(" ", "Space", 32, Some(" ")),
        "arrowleft" | "left" => return fixed("ArrowLeft", "ArrowLeft", 37, None),
        "arrowup" | "up" => return fixed("ArrowUp", "ArrowUp", 38, None),
        "arrowright" | "right" => return fixed("ArrowRight", "ArrowRight", 39, None),
        "arrowdown" | "down" => return fixed("ArrowDown", "ArrowDown", 40, None),
        "pageup" => return fixed("PageUp", "PageUp", 33, None),
        "pagedown" => return fixed("PageDown", "PageDown", 34, None),
        "end" => return fixed("End", "End", 35, None),
        "home" => return fixed("Home", "Home", 36, None),
        _ => {}
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=12).contains(&n)
    {
        let k = format!("F{n}");
        return Some((k.clone(), k, 111 + n, None));
    }
    let mut chars = s.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let up = c.to_ascii_uppercase();
    let (code, vk) = match up {
        'A'..='Z' => (format!("Key{up}"), up as u32),
        '0'..='9' => (format!("Digit{up}"), up as u32),
        _ => (String::new(), 0),
    };
    Some((c.to_string(), code, vk, Some(c.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chords() {
        let c = Chord::parse("Control+Shift+a").unwrap();
        assert_eq!(c.modifiers, CTRL | SHIFT);
        assert_eq!(c.vk, 0x41);
        assert!(c.text.is_none());
        assert_eq!(Chord::parse("+").unwrap().key, "+");
        assert_eq!(Chord::parse("Control++").unwrap().modifiers, CTRL);
        assert_eq!(Chord::parse("enter").unwrap().vk, 13);
        assert!(Chord::parse("Hyper+a").is_err());
        assert!(Chord::parse("nonsense").is_err());
    }

    #[test]
    fn clipboard_is_off_limits() {
        for k in [
            "Control+v",
            "Meta+C",
            "ctrl+x",
            "Shift+Insert",
            "Shift+Delete",
        ] {
            assert!(Chord::parse(k).is_err(), "{k}");
        }
        assert!(Chord::parse("v").is_ok());
    }
}
