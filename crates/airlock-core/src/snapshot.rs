//! Turns collected page lines into what the agent reads: full text, a filtered
//! view, or the difference from what it saw last.

use std::fmt::Write;
use std::time::Duration;

use crate::redact;
use serde::Deserialize;
use similar::{Algorithm, ChangeTag, TextDiff};

/// Result of `__airlock.snap()` for one frame.
#[derive(Debug, Deserialize)]
pub(crate) struct FrameSnap {
    pub lines: Vec<String>,
    pub title: String,
    pub url: String,
    pub focused: Option<String>,
    pub scroll: Option<Scroll>,
    pub truncated: bool,
}

#[derive(Debug, Deserialize, Clone, Copy)]
pub(crate) struct Scroll {
    pub y: i64,
    pub h: i64,
    pub vh: i64,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct PageView {
    pub url: String,
    pub title: String,
    pub focused: Option<String>,
    pub scroll: Option<Scroll>,
    pub lines: Vec<String>,
    pub truncated: bool,
}

pub const DEFAULT_MAX_CHARS: usize = 16_000;

impl PageView {
    /// Puts the page and the frames in it together, in this order.
    pub fn new(frames: Vec<FrameSnap>) -> Self {
        let mut frames = frames.into_iter();
        let Some(main) = frames.next() else {
            return Self::default();
        };
        let mut view = Self {
            url: main.url,
            title: main.title,
            focused: main.focused,
            scroll: main.scroll,
            lines: main.lines,
            truncated: main.truncated,
        };
        for k in frames.filter(|k| !k.lines.is_empty()) {
            view.lines
                .push(format!("--- iframe {:?} {}", k.title, redact::url(&k.url)));
            view.lines.extend(k.lines);
            view.truncated |= k.truncated;
            if k.focused.is_some() {
                view.focused = k.focused;
            }
        }
        view
    }

    /// Facts we vouch for; the page's own words are not among them.
    pub fn header(&self) -> String {
        let mut s = format!("url: {}\n", redact::url(&self.url));
        if let Some(sc) = self.scroll.filter(|s| s.h > s.vh + 4) {
            let _ = writeln!(s, "scroll: {}/{} (viewport {})", sc.y, sc.h - sc.vh, sc.vh);
        }
        if let Some(f) = &self.focused {
            let _ = writeln!(s, "focused: {f}");
        }
        if self.truncated {
            s.push_str("note: page is very large; only the first part was read\n");
        }
        s
    }

    pub fn full(&self, offset: usize, max_chars: usize) -> String {
        paginate(&self.lines, offset, max_chars)
    }

    /// Lines containing any of the `|`-separated terms, with their line numbers.
    pub fn find(&self, query: &str, offset: usize, max_chars: usize) -> String {
        let terms: Vec<String> = query
            .split('|')
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        let hits: Vec<String> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                let l = l.to_lowercase();
                terms.iter().any(|t| l.contains(t))
            })
            .map(|(i, l)| format!("{i}: {l}"))
            .collect();
        if hits.is_empty() {
            return format!(
                "(no line matches {query:?} in {} lines)\n",
                self.lines.len()
            );
        }
        paginate(&hits, offset, max_chars)
    }

    /// `None` when the page changed so much that a diff would not be shorter.
    pub fn diff_from(&self, old: &PageView, max_chars: usize) -> Option<String> {
        if old.lines == self.lines {
            return Some("(no visible change)\n".into());
        }
        let a: Vec<&str> = old.lines.iter().map(String::as_str).collect();
        let b: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        let diff = TextDiff::configure()
            .algorithm(Algorithm::Patience)
            .timeout(Duration::from_millis(100))
            .diff_slices(&a, &b);
        let mut out = String::new();
        let mut last_equal: Option<&str> = None;
        let mut in_hunk = false;
        for c in diff.iter_all_changes() {
            let sign = match c.tag() {
                ChangeTag::Equal => {
                    last_equal = Some(c.value());
                    in_hunk = false;
                    continue;
                }
                ChangeTag::Delete => '-',
                ChangeTag::Insert => '+',
            };
            if !in_hunk {
                in_hunk = true;
                if let Some(ctx) = last_equal {
                    let _ = writeln!(out, "@ after: {}", clip(ctx, 80));
                }
            }
            let _ = writeln!(out, "{sign} {}", c.value());
        }
        let full: usize = self.lines.iter().map(|l| l.len() + 1).sum();
        if out.len() > max_chars || out.len() * 10 > full * 7 {
            return None;
        }
        Some(out)
    }
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn paginate(lines: &[String], offset: usize, max_chars: usize) -> String {
    let mut out = String::new();
    let mut i = offset;
    while i < lines.len() {
        let l = &lines[i];
        if out.is_empty() && l.len() > max_chars {
            // A single enormous line would otherwise never fit any page.
            let _ = writeln!(
                out,
                "{}",
                clip(l, max_chars / l.chars().last().map_or(1, char::len_utf8))
            );
            i += 1;
            break;
        }
        if out.len() + l.len() > max_chars {
            break;
        }
        out.push_str(l);
        out.push('\n');
        i += 1;
    }
    if i < lines.len() {
        let _ = writeln!(
            out,
            "(… {} more lines; continue with offset={i})",
            lines.len() - i
        );
    }
    if out.is_empty() {
        out.push_str("(empty)\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(lines: &[&str]) -> PageView {
        PageView {
            lines: lines.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn diff_reports_only_changes_with_context() {
        let a = view(&[
            "one",
            "two",
            "three",
            "four",
            "a much longer line of page text",
            "another long line",
        ]);
        let mut b = a.clone();
        b.lines[3] = "FOUR".into();
        let d = b.diff_from(&a, 1000).unwrap();
        assert_eq!(d, "@ after: three\n- four\n+ FOUR\n");
        assert_eq!(a.diff_from(&a, 1000).unwrap(), "(no visible change)\n");
    }

    #[test]
    fn diff_gives_up_when_everything_changed() {
        assert!(
            view(&["x", "y"])
                .diff_from(&view(&["a", "b"]), 1000)
                .is_none()
        );
    }

    #[test]
    fn pagination_covers_every_line_exactly_once() {
        let v = view(&["aaaa", "bbbb", "cccc", "dddd"]);
        let p = v.full(0, 10);
        assert!(p.starts_with("aaaa\nbbbb\n(… 2 more lines; continue with offset=2"));
        assert_eq!(v.full(2, 100), "cccc\ndddd\n");
        // One oversized line still makes progress.
        let v = view(&["é".repeat(100).as_str(), "next"]);
        assert!(v.full(0, 40).contains("offset=1"));
    }
}
