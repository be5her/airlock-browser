//! A task and its conversation, as it is kept.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use airlock_core::history::Entry;
use airlock_core::vault::Guard;
use airlock_core::vault::providers::Choice;
use serde::{Deserialize, Serialize};

use crate::wire::{Answer, Call, Told, ToolResult, Trouble, Turn, Usage};

/// What the user asks for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub text: String,
    pub account: Option<String>,
    /// On a copy of the account that cannot change anything.
    #[serde(default)]
    pub copy: bool,
    /// How closely the agent is watched. The account's own setting counts if it is stricter.
    pub guard: Guard,
    pub model: Choice,
    /// Where to begin, if not at the account's start page.
    #[serde(default)]
    pub url: Option<String>,
    /// The only files of the user that the agent may offer for an upload.
    #[serde(default)]
    pub files: Vec<PathBuf>,
}

/// Why a task cannot go on by itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "kebab-case")]
pub enum Halt {
    /// The AI provider does not answer.
    #[serde(rename_all = "camelCase")]
    Provider {
        provider: String,
        name: String,
        trouble: Trouble,
    },
    /// The browser could not be opened.
    Browser { code: String, message: String },
    /// It has worked for very long without a word from the user.
    Long,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum State {
    Working,
    /// It has said something and waits for what the user says to it.
    Idle,
    Stopped {
        halt: Halt,
    },
    Finished,
    /// Somebody or something ended it before that.
    Ended {
        why: String,
    },
}

impl State {
    pub fn is_over(&self) -> bool {
        matches!(self, Self::Finished | Self::Ended { .. })
    }
}

/// What happened to the task itself, and not in its browser.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Own {
    Stopped {
        halt: Halt,
    },
    /// The user has chosen another model.
    Model {
        name: String,
    },
    Finished,
    /// The browser was opened again.
    Reopened,
    /// The conversation was summarized for the model.
    Shortened,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnLine {
    pub at: u64,
    #[serde(flatten)]
    pub own: Own,
}

/// One line of what the user sees.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Line {
    Own(OwnLine),
    Seen(Entry),
}

/// What lists show of a task.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Head {
    pub id: String,
    /// Seconds since 1970.
    pub created: u64,
    pub changed: u64,
    pub name: String,
    pub short: String,
    pub order: Order,
    /// The name of its model.
    pub model: String,
    pub state: State,
    pub usage: Usage,
    /// Dollars, as far as they are known.
    pub cost: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Talk {
    pub head: Head,
    /// Whether the model has given it its name.
    pub named: bool,
    pub lines: Vec<Line>,
    /// What the model gets to read.
    pub turns: Vec<Arc<Turn>>,
    /// Results of the last answer's calls, until all of them are there.
    #[serde(default)]
    pub results: Vec<ToolResult>,
    /// The call that is running.
    #[serde(default)]
    pub running: Option<String>,
    /// What Airlock said about the session at the beginning.
    #[serde(default)]
    pub about: String,
    /// All that the user has written, for when the rest is summarized.
    pub asked: Vec<String>,
    /// Where the browser was last.
    #[serde(default)]
    pub place: Option<String>,
    /// Tokens the model has read and written last, which is how long this is.
    #[serde(default)]
    pub length: u64,
    /// Tells whether what stands before the conversation is still the same.
    #[serde(default)]
    pub frame: Option<u64>,
}

pub fn now() -> u64 {
    now_ms() / 1000
}

pub fn now_ms() -> u64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH);
    d.map_or(0, |d| d.as_millis() as u64)
}

/// The first words of a text, up to a number of characters.
pub fn first_words(text: &str, most: usize) -> String {
    let mut out = String::new();
    for w in text.split_whitespace() {
        let length = out.chars().count() + w.chars().count() + 1;
        if length > most {
            if out.is_empty() {
                out.extend(w.chars().take(most - 1));
            }
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

impl Talk {
    pub fn new(id: String, order: Order, model: String) -> Self {
        let line = order.text.trim().lines().next().unwrap_or_default();
        Self {
            head: Head {
                id,
                created: now(),
                changed: now(),
                name: first_words(line, 60),
                short: first_words(line, 18),
                order,
                model,
                state: State::Working,
                usage: Usage::default(),
                cost: None,
            },
            named: false,
            lines: Vec::new(),
            turns: Vec::new(),
            results: Vec::new(),
            running: None,
            about: String::new(),
            asked: Vec::new(),
            place: None,
            length: 0,
            frame: None,
        }
    }

    pub fn line(&mut self, own: Own) {
        self.lines.push(Line::Own(OwnLine { at: now_ms(), own }));
    }

    pub fn last_answer(&self) -> Option<&Answer> {
        match self.turns.last().map(|t| &**t) {
            Some(Turn::Answer(a)) => Some(a),
            _ => None,
        }
    }

    /// Calls of the last answer that have no result yet.
    pub fn open_calls(&self) -> Vec<Call> {
        let calls = self.last_answer().map_or(&[][..], |a| &a.calls);
        calls[self.results.len().min(calls.len())..].to_vec()
    }

    pub fn result(&mut self, c: &Call, text: &str, failed: bool) {
        self.running = None;
        self.results.push(ToolResult {
            id: c.id.clone(),
            name: c.name.clone(),
            text: text.into(),
            image: None,
            failed,
        });
    }

    /// Hands the results to the model once every call has one.
    pub fn hand_over(&mut self) {
        if !self.results.is_empty() && self.open_calls().is_empty() {
            let results = std::mem::take(&mut self.results);
            self.turns.push(Arc::new(Turn::Told(Told {
                results,
                texts: vec![],
            })));
        }
    }

    /// Adds words to what the model reads next.
    pub fn tell(&mut self, texts: Vec<String>) {
        if texts.is_empty() {
            return;
        }
        if let Some(t) = self.turns.last_mut()
            && let Turn::Told(t) = Arc::make_mut(t)
        {
            t.texts.extend(texts);
            return;
        }
        self.turns.push(Arc::new(Turn::Told(Told {
            results: vec![],
            texts,
        })));
    }

    /// Closes what was left open when the task ended in the middle of something.
    pub fn mend(&mut self) {
        let running = self.running.take();
        for c in self.open_calls() {
            let text = match running.as_ref() == Some(&c.id) {
                true => {
                    "Interrupted. It may have been done, in part or in full: check before you repeat it."
                }
                false => "Not done. The task was interrupted before this.",
            };
            self.result(&c, text, true);
        }
        self.hand_over();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airlock_core::history::Event;
    use serde_json::json;

    pub fn order(text: &str) -> Order {
        Order {
            text: text.into(),
            account: None,
            copy: false,
            guard: Guard::Sensitive,
            model: Choice {
                provider: "p".into(),
                model: "m".into(),
            },
            url: None,
            files: vec![],
        }
    }

    #[test]
    fn names_are_whole_words_until_the_model_gives_better_ones() {
        let t = Talk::new(
            "a".into(),
            order("Collect the April statements from the bank and file them all today\nand more"),
            "M".into(),
        );
        assert_eq!(
            t.head.name,
            "Collect the April statements from the bank and file them all…"
        );
        assert_eq!(t.head.short, "Collect the April…");
        assert_eq!(first_words("Unbelievablylongword", 8), "Unbelie…");
        assert_eq!(first_words("نص عربي", 60), "نص عربي");
    }

    #[test]
    fn an_interrupted_answer_is_completed_and_says_what_may_have_happened() {
        let mut t = Talk::new("a".into(), order("x"), "M".into());
        t.tell(vec!["x".into()]);
        let call = |id: &str| Call {
            id: id.into(),
            name: "act".into(),
            input: json!({}),
            broken: None,
        };
        let calls = vec![call("1"), call("2"), call("3")];
        t.turns.push(Arc::new(Turn::Answer(Answer {
            provider: String::new(),
            model: String::new(),
            text: String::new(),
            calls: calls.clone(),
            raw: vec![],
        })));
        t.result(&calls[0], "fine", false);
        t.running = Some("2".into());
        t.mend();
        t.tell(vec!["go on".into()]);
        assert_eq!(t.turns.len(), 3);
        let Turn::Told(told) = &*t.turns[2] else {
            panic!()
        };
        let said: Vec<_> = told
            .results
            .iter()
            .map(|r| (r.id.as_str(), r.failed))
            .collect();
        assert_eq!(said, [("1", false), ("2", true), ("3", true)]);
        assert!(told.results[1].text.contains("may have been done"));
        assert!(told.results[2].text.starts_with("Not done"));
        assert_eq!(told.texts, ["go on"]);
    }

    #[test]
    fn lines_of_both_kinds_survive_being_stored() {
        let mut t = Talk::new("a".into(), order("x"), "M".into());
        t.line(Own::Finished);
        t.lines.push(Line::Seen(Entry {
            at: 5,
            event: Event::Paused,
        }));
        t.lines.push(Line::Seen(Entry {
            at: 6,
            event: Event::Said { text: "hi".into() },
        }));
        let raw = serde_json::to_string(&t).unwrap();
        let back: Talk = serde_json::from_str(&raw).unwrap();
        assert!(matches!(
            back.lines[0],
            Line::Own(OwnLine {
                own: Own::Finished,
                ..
            })
        ));
        assert!(
            matches!(&back.lines[2], Line::Seen(Entry { event: Event::Said { text }, .. }) if text == "hi")
        );
    }
}
