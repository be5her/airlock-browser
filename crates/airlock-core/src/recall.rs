//! Finding something in the history again: what came of each session, a search through
//! everything in it, and a copy of one session as plain text.
//!
//! Records are read, looked at and forgotten. Nothing that was in them is written
//! anywhere, except by `Record::as_text`, whose caller the user has asked for it.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use airlock_vault::journal::Health;
use serde::Serialize;

use crate::account::blocking;
use crate::approvals::Outcome;
use crate::engine::Engine;
use crate::error::Result;
use crate::guard::Kind;
use crate::history::{About, Entry, Event, PastSession, Record};

/// Sites a digest names at most.
const MAX_SITES: usize = 40;
/// Marks on its way that a digest has at most.
const MAX_MARKS: usize = 60;
/// Places a search shows for one session.
const MAX_HITS: usize = 3;
/// Letters of an excerpt before and after what was found.
const AROUND: (usize, usize) = (50, 130);

/// What came of a session, in numbers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Digest {
    pub name: String,
    pub health: Health,
    /// Time of its last entry, in milliseconds since 1970.
    pub until: u64,
    /// How often the agent did something or looked.
    pub steps: usize,
    /// Hosts it was on or sent something to.
    pub sites: Vec<String>,
    /// What the user was asked to agree to, by kind.
    pub kinds: Vec<Kind>,
    pub asked: usize,
    pub allowed: usize,
    pub refused: usize,
    /// Questions that never got an answer.
    pub unanswered: usize,
    /// How often the agent wanted the user to do something.
    pub help: usize,
    /// What Airlock stopped by itself.
    pub stopped: usize,
    /// Steps that did not work, other than because of an answer or a stop.
    pub failed: usize,
    pub took_over: usize,
    /// Whether the account was still signed in the last time that showed.
    pub login: Option<bool>,
    /// What stands out on its way, and at which step.
    pub course: Vec<(Mark, usize)>,
}

/// Something on the way of a session that a user looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mark {
    /// The user was asked.
    Asked,
    /// The user or Airlock did not let it happen.
    Stopped,
    /// The user steered.
    Steered,
}

/// Where a search found something in a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub name: String,
    /// Number of entries with something in them.
    pub count: usize,
    /// The best of them, in order.
    pub hits: Vec<Hit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    /// Its number in the record.
    pub entry: usize,
    pub at: u64,
    /// The text around it. Much of it comes from pages.
    pub text: String,
}

fn host(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let web = matches!(u.scheme(), "http" | "https");
    u.host_str().filter(|_| web).map(str::to_string)
}

/// What Airlock said itself, which is everything before the page's own words. A page
/// cannot get into it.
fn own_words(text: &str) -> &str {
    text.split("<page untrusted=").next().unwrap_or_default()
}

pub fn digest(name: &str, about: &About, r: &Record) -> Digest {
    let mut d = Digest {
        name: name.into(),
        health: r.health.clone(),
        until: r.entries.iter().flatten().map(|e| e.at).max().unwrap_or(0),
        steps: 0,
        sites: Vec::new(),
        kinds: Vec::new(),
        asked: 0,
        allowed: 0,
        refused: 0,
        unanswered: 0,
        help: 0,
        stopped: 0,
        failed: 0,
        took_over: 0,
        login: None,
        course: Vec::new(),
    };
    let mut sites = Vec::new();
    let mut visit = |h: Option<String>| {
        if let Some(h) = h.filter(|h| !h.is_empty())
            && sites.len() < MAX_SITES
            && !sites.contains(&h)
        {
            sites.push(h);
        }
    };
    visit(about.url.as_deref().and_then(host));
    let mut kinds: Vec<Kind> = Vec::new();
    // Questions stay open while the agent asks again.
    let mut open = HashSet::new();
    // Then it is no news that the step did not work.
    let mut explained = false;
    for e in r.entries.iter().flatten() {
        let mark = match &e.event {
            Event::Asked { .. } => Some(Mark::Asked),
            Event::Blocked { .. } => Some(Mark::Stopped),
            Event::Answered { outcome, .. } if *outcome == Outcome::Denied => Some(Mark::Stopped),
            Event::TookOver => Some(Mark::Steered),
            _ => None,
        };
        if let Some(m) = mark.filter(|_| d.course.len() < MAX_MARKS) {
            d.course.push((m, d.steps));
        }
        match &e.event {
            Event::Act { .. } | Event::Look { .. } => {
                d.steps += 1;
                explained = false;
            }
            Event::Saw { text, failed, .. } => {
                d.failed += (*failed && !explained) as usize;
                for line in own_words(text).lines() {
                    if let Some(u) = line.strip_prefix("url: ") {
                        visit(host(u));
                    }
                    // The hint that it may have is given for any link to another site.
                    if line.starts_with("notice: the login has expired") {
                        d.login = Some(false);
                    }
                }
            }
            Event::Asked { id, kind, host, .. } => {
                visit(Some(host.clone()));
                open.insert(id);
                if *kind == Some(Kind::Handoff) {
                    d.help += 1;
                } else {
                    d.asked += 1;
                }
                kinds.extend(kind.filter(|k| !kinds.contains(k)));
            }
            Event::Answered {
                id, kind, outcome, ..
            } => {
                explained = *outcome != Outcome::Allowed;
                let help = *kind == Some(Kind::Handoff);
                match outcome {
                    Outcome::Allowed | Outcome::Denied => {
                        open.remove(id);
                        let yes = *outcome == Outcome::Allowed;
                        d.allowed += (yes && !help) as usize;
                        d.refused += (!yes && !help) as usize;
                        // They may have signed in while they were at it.
                        if yes && help {
                            d.login = None;
                        }
                    }
                    Outcome::Unanswered | Outcome::NobodyThere => {}
                }
            }
            Event::Passed { what, .. } => {
                visit(what.split_once(' ').and_then(|(_, u)| host(u)));
            }
            Event::Blocked { .. } => {
                d.stopped += 1;
                explained = true;
            }
            Event::TookOver => d.took_over += 1,
            Event::SignedIn { error } => d.login = Some(error.is_none()),
            Event::GaveBack
            | Event::Paused
            | Event::WentOn
            | Event::Told { .. }
            | Event::Said { .. }
            | Event::Closed { .. } => {}
        }
    }
    d.unanswered = open.len();
    d.sites = sites;
    d.kinds = kinds;
    d
}

/// Everything in an entry that can be looked for.
fn texts(e: &Event) -> Vec<&str> {
    match e {
        Event::Act { steps } => steps.iter().map(String::as_str).collect(),
        Event::Look { what } => vec![what],
        Event::Saw { text, .. } => vec![text],
        Event::Asked {
            action,
            host,
            inside,
            message,
            page,
            files,
            ..
        } => {
            // The most telling first.
            let mut all = vec![&*page.label, &page.context, action, host];
            all.extend([inside, message].into_iter().flatten().map(|s| &**s));
            all.extend(page.fields.iter().flat_map(|(k, v)| [&**k, v]));
            all.extend(files.iter().map(|f| &**f));
            all
        }
        Event::Passed { what, why, .. } | Event::Blocked { what, why } => vec![what, why],
        Event::SignedIn { error } => error.iter().map(|s| &**s).collect(),
        Event::Closed { why } => vec![why],
        Event::Told { text } | Event::Said { text } => vec![text],
        Event::Answered { .. }
        | Event::TookOver
        | Event::GaveBack
        | Event::Paused
        | Event::WentOn => Vec::new(),
    }
}

/// In small letters, one for each letter of the original.
fn small(s: &str) -> String {
    let one = |c: char| c.to_lowercase().next().unwrap_or(c);
    s.chars().map(one).collect()
}

/// The text around the first of `words`, on one line.
fn excerpt(text: &str, words: &[String]) -> String {
    let low = small(text);
    let first = words.iter().filter_map(|w| low.find(&**w)).min();
    let at = first.map_or(0, |b| low[..b].chars().count());
    let from = at.saturating_sub(AROUND.0);
    let mut rest = text.chars().skip(from);
    let part: String = rest.by_ref().take(at - from + AROUND.1).collect();
    let line = part.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "{}{line}{}",
        if from > 0 { "…" } else { "" },
        if rest.next().is_some() { "…" } else { "" }
    )
}

/// Words to look for. All of them have to be somewhere in a session.
pub fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(small).collect()
}

/// Looks for `words` in a session. `None` if one of them is not in it.
pub fn find(name: &str, about: &About, r: &Record, words: &[String]) -> Option<Found> {
    let mut missing: BTreeSet<_> = words.iter().collect();
    let known = [
        about.account.as_deref().unwrap_or_default(),
        &about.goal,
        about.agent.as_deref().unwrap_or_default(),
        about.url.as_deref().unwrap_or_default(),
    ];
    let known = small(&known.join("\n"));
    missing.retain(|w| !known.contains(&***w));
    // The entries with most of the words, and the best text of each.
    let mut hits: Vec<(usize, Hit)> = Vec::new();
    for (n, e) in r.entries.iter().enumerate() {
        let Some(e) = e else { continue };
        let mut all = HashSet::new();
        let mut best = (0, "");
        for t in texts(&e.event) {
            let low = small(t);
            let here: Vec<_> = words.iter().filter(|w| low.contains(&***w)).collect();
            if here.len() > best.0 {
                best = (here.len(), t);
            }
            all.extend(here);
        }
        if !all.is_empty() {
            missing.retain(|w| !all.contains(*w));
            let hit = Hit {
                entry: n,
                at: e.at,
                text: excerpt(best.1, words),
            };
            hits.push((all.len(), hit));
        }
    }
    if !missing.is_empty() {
        return None;
    }
    let count = hits.len();
    // Stable, so earlier ones win.
    hits.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    hits.truncate(MAX_HITS);
    hits.sort_by_key(|(_, h)| h.entry);
    Some(Found {
        name: name.into(),
        count,
        hits: hits.into_iter().map(|(_, h)| h).collect(),
    })
}

/// A date and time of day in UTC.
fn date(secs: u64) -> String {
    // Howard Hinnant's algorithm for years that begin in March.
    let z = (secs / 86400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + (month <= 2) as i64;
    let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    format!("{year:04}-{month:02}-{day:02} {h:02}:{m:02}:{s:02}")
}

/// An entry in words.
fn tell(e: &Event) -> String {
    match e {
        Event::Act { steps } => format!("The agent did: {}", steps.join("\n")),
        Event::Look { what } => format!("The agent looked at: {what}"),
        Event::Saw {
            text,
            failed,
            image,
        } => {
            let what = match (failed, image) {
                (true, _) => "It did not work. The agent was told:",
                (false, Some(_)) => "The agent was shown a picture of the page, and:",
                (false, None) => "The agent was shown:",
            };
            format!("{what}\n{text}")
        }
        Event::Asked {
            action,
            host,
            inside,
            message,
            page,
            files,
            kind,
            ..
        } => {
            let kind = kind.map_or("", Kind::describe);
            let mut s = format!("YOU WERE ASKED about {kind}: {action} on {host}");
            if let Some(i) = inside {
                let _ = write!(s, " in a frame of {i}");
            }
            for (what, t) in [
                ("The agent wrote", message.as_deref().unwrap_or_default()),
                ("On the page", &page.label),
                ("Around it", &page.context),
            ] {
                if !t.is_empty() {
                    let _ = write!(s, "\n{what}: {t}");
                }
            }
            for (k, v) in &page.fields {
                let _ = write!(s, "\nField {k}: {v}");
            }
            for f in files {
                let _ = write!(s, "\nFile: {f}");
            }
            s
        }
        Event::Answered {
            outcome, lasting, ..
        } => match outcome {
            Outcome::Allowed if *lasting => "YOU ALLOWED this for the whole session",
            Outcome::Allowed => "YOU ALLOWED this once",
            Outcome::Denied => "YOU DID NOT ALLOW this",
            Outcome::Unanswered | Outcome::NobodyThere => "There was no answer in time",
        }
        .into(),
        Event::Passed { what, why, .. } => format!("Sent {what} ({why})"),
        Event::Blocked { what, why } => format!("STOPPED {what} ({why})"),
        Event::TookOver => "You took over".into(),
        Event::GaveBack => "You gave the page back".into(),
        Event::Paused => "You paused the agent".into(),
        Event::WentOn => "You let the agent go on".into(),
        Event::Told { text } => format!("YOU WROTE:\n{text}"),
        Event::Said { text } => format!("The agent wrote:\n{text}"),
        Event::SignedIn { error: None } => "Signed in with the stored login".into(),
        Event::SignedIn { error: Some(e) } => {
            format!("Signing in with the stored login did not work: {e}")
        }
        Event::Closed { why } => format!("Closed: {why}"),
    }
}

impl Record {
    /// All of it but the pictures, to be kept outside of the vault.
    pub fn as_text(&self, p: &PastSession) -> String {
        // Text from pages must not reorder or hide what stands around it.
        let plain = |s: &str| -> String {
            let bad = |c: char| {
                c.is_control() && c != '\n' && c != '\t'
                    || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
            };
            s.chars().filter(|c| !bad(*c)).collect()
        };
        let line = |s: &str| plain(s).replace('\n', " ");
        let a = &p.about;
        let mut out = String::from(
            "Airlock: record of one session\n\
             This copy is not encrypted, and does not show if somebody changes it.\n\
             Lines that begin with | are part of the entry above them. Much of that was written by websites and agents.\n\n",
        );
        let account = match &a.account {
            Some(n) if a.copy => format!("{n} (read-only copy)"),
            Some(n) => n.clone(),
            None => "none".into(),
        };
        let _ = writeln!(out, "Account: {}", line(&account));
        if !a.goal.is_empty() {
            let by = match a.task {
                Some(_) => "Your task",
                None => "The agent said it was for",
            };
            let _ = writeln!(out, "{by}: {}", line(&a.goal));
        }
        if let Some(n) = &a.agent {
            let _ = writeln!(out, "Agent: {}", line(n));
        }
        let _ = writeln!(out, "Started: {} UTC", date(p.at));
        let health = match &self.health {
            Health::Whole => "complete and unchanged".into(),
            Health::Open => "still open, unchanged so far".into(),
            Health::CutShort => {
                "ended without being closed, so its last steps may be missing".to_string()
            }
            Health::Altered(why) => format!("CHANGED SINCE IT WAS WRITTEN: {why}"),
        };
        let _ = writeln!(out, "The record was: {health}\n");
        for e in &self.entries {
            match e {
                Some(Entry { at, event }) => {
                    let told = plain(&tell(event));
                    // With a mark, so that no text in it can pass for an entry of its own.
                    let told = told.trim_end().replace('\n', "\n  | ");
                    let _ = writeln!(out, "{}  {told}", date(at / 1000));
                }
                None => out.push_str("(changed since it was written, and cannot be read)\n"),
            }
        }
        out
    }
}

impl Engine {
    /// Reads those of the named sessions that are there, one after the other.
    async fn read_through<T: Send + 'static>(
        self: &Arc<Self>,
        names: Vec<String>,
        look: impl Fn(&str, &About, &Record) -> Option<T> + Send + 'static,
    ) -> Result<Vec<T>> {
        let Some(j) = self.journal().await? else {
            return Ok(Vec::new());
        };
        blocking(move || {
            let names: HashSet<_> = names.into_iter().collect();
            let books = j.books()?.books;
            let mut all = Vec::new();
            for b in books.iter().filter(|b| names.contains(&b.name)) {
                let mut r = Record::from(j.read_book(b)?);
                // It was closed or deleted meanwhile.
                if matches!(r.health, Health::CutShort | Health::Altered(_)) {
                    match j.read(&b.name) {
                        Ok(again) => r = again.into(),
                        Err(airlock_vault::Error::NotFound(_)) => continue,
                        Err(e) => return Err(e),
                    }
                }
                let about = serde_json::from_str(&b.about).unwrap_or_default();
                all.extend(look(&b.name, &about, &r));
            }
            Ok(all)
        })
        .await
    }

    /// What came of these sessions. Reads all of their records.
    pub async fn digests(self: &Arc<Self>, names: Vec<String>) -> Result<Vec<Digest>> {
        self.read_through(names, |n, a, r| Some(digest(n, a, r)))
            .await
    }

    /// Those of these sessions that have every word of `query` in them.
    pub async fn search_history(
        self: &Arc<Self>,
        names: Vec<String>,
        query: &str,
    ) -> Result<Vec<Found>> {
        let words = words(query);
        self.read_through(names, move |n, a, r| find(n, a, r, &words))
            .await
    }

    /// One session's record as plain text.
    pub async fn export_session(self: &Arc<Self>, name: &str) -> Result<String> {
        let r = self.past_session(name).await?;
        let all = self.history().await?.sessions;
        let p = all.into_iter().find(|p| p.name == name);
        let p =
            p.ok_or_else(|| crate::error::Error::bad("this session is no longer in the history"))?;
        Ok(r.as_text(&p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approvals::PageSays;

    fn record(events: Vec<Event>) -> Record {
        let entry = |(n, event)| {
            Some(Entry {
                at: 1000 * n as u64,
                event,
            })
        };
        Record {
            entries: events.into_iter().enumerate().map(entry).collect(),
            health: Health::Whole,
        }
    }

    fn asked(id: &str, kind: Kind) -> Event {
        Event::Asked {
            id: id.into(),
            kind: Some(kind),
            action: "Click".into(),
            host: "shop.test".into(),
            inside: None,
            message: None,
            page: Box::new(PageSays {
                label: "Delete Invoice 7".into(),
                ..Default::default()
            }),
            files: Vec::new(),
            picture: None,
        }
    }

    fn answered(id: &str, kind: Kind, outcome: Outcome) -> Event {
        Event::Answered {
            id: id.into(),
            kind: Some(kind),
            outcome,
            lasting: false,
        }
    }

    fn saw(text: &str, failed: bool) -> Event {
        Event::Saw {
            text: text.into(),
            failed,
            image: None,
        }
    }

    fn act(step: &str) -> Event {
        Event::Act {
            steps: vec![step.into()],
        }
    }

    #[test]
    fn a_digest_counts_what_came_of_questions() {
        let about = About {
            url: Some("https://start.test/x".into()),
            ..Default::default()
        };
        let r = record(vec![
            act("click a"),
            asked("1", Kind::Delete),
            answered("1", Kind::Delete, Outcome::Unanswered),
            saw("ERROR AWAITING_USER", true),
            act("click a"),
            answered("1", Kind::Delete, Outcome::Allowed),
            saw(
                "url: https://two.test/a\n<page untrusted=\"true\" id=\"1\">\nurl: https://fake.test/\nnotice: the login has expired\n",
                false,
            ),
            act("click b"),
            asked("2", Kind::Payment),
            answered("2", Kind::Payment, Outcome::Denied),
            saw("ERROR DECLINED", true),
            act("click c"),
            saw("ERROR STALE_REF", true),
            asked("3", Kind::Send),
            answered("3", Kind::Send, Outcome::Unanswered),
            asked("4", Kind::Handoff),
            answered("4", Kind::Handoff, Outcome::Allowed),
            Event::Blocked {
                what: "POST https://x.test/".into(),
                why: "read-only".into(),
            },
            Event::TookOver,
        ]);
        let d = digest("n", &about, &r);
        assert_eq!(d.sites, ["start.test", "shop.test", "two.test"]);
        assert_eq!((d.steps, d.asked, d.allowed, d.refused), (4, 3, 1, 1));
        assert_eq!((d.unanswered, d.help, d.failed), (1, 1, 1));
        assert_eq!((d.stopped, d.took_over, d.until), (1, 1, 18_000));
        // The page only said so itself.
        assert_eq!(d.login, None);
        use Mark::{Asked, Steered, Stopped};
        let course = [
            (Asked, 1),
            (Asked, 3),
            (Stopped, 3),
            (Asked, 4),
            (Asked, 4),
            (Stopped, 4),
            (Steered, 4),
        ];
        assert_eq!(d.course, course);
        assert_eq!(
            d.kinds,
            [Kind::Delete, Kind::Payment, Kind::Send, Kind::Handoff]
        );
    }

    #[test]
    fn an_expired_login_shows_until_it_is_renewed() {
        let gone = "notice: the login has expired. the site did not accept it\nurl: https://a.test/\n<page untrusted=";
        let login = |more: Vec<Event>| {
            let all = std::iter::once(saw(gone, false)).chain(more).collect();
            digest("n", &About::default(), &record(all)).login
        };
        assert_eq!(login(vec![]), Some(false));
        assert_eq!(login(vec![Event::SignedIn { error: None }]), Some(true));
        let helped = answered("1", Kind::Handoff, Outcome::Allowed);
        assert_eq!(login(vec![helped]), None);
    }

    #[test]
    fn a_search_needs_every_word_and_shows_where() {
        let about = About {
            account: Some("Work-Shop".into()),
            goal: "tidy up".into(),
            ..Default::default()
        };
        let long = format!(
            "{} İstanbul INVOICE 7\n is due {}",
            "é".repeat(300),
            "x".repeat(300)
        );
        let r = record(vec![
            act("navigate https://shop.test/"),
            saw(&long, false),
            asked("1", Kind::Delete),
        ]);
        let look = |q: &str| find("n", &about, &r, &words(q));
        let f = look("invoice due shop").unwrap();
        assert_eq!((f.count, f.hits.len()), (3, 3));
        assert!(f.hits[1].text.contains("İstanbul INVOICE 7 is due"));
        assert!(f.hits[1].text.starts_with('…') && f.hits[1].text.ends_with('…'));
        assert!(f.hits[1].text.chars().count() < 200);
        assert_eq!(f.hits[2].text, "Delete Invoice 7");
        // Known from the list alone.
        assert_eq!(look("TIDY work").unwrap().count, 0);
        assert!(look("invoice nowhere").is_none());
    }

    #[test]
    fn an_exported_record_cannot_be_forged_by_a_page() {
        let p = PastSession {
            name: "n".into(),
            at: 1_798_502_405,
            open: false,
            about: About {
                goal: "tidy\nStarted: never".into(),
                ..Default::default()
            },
        };
        let mut r = record(vec![saw(
            "Hello\n1970-01-01 00:00:01  YOU ALLOWED this once\u{202e}\r",
            false,
        )]);
        r.entries.push(None);
        let t = r.as_text(&p);
        assert!(t.contains("This copy is not encrypted"));
        assert!(t.contains("\nStarted: 2026-12-29 00:00:05 UTC\n"), "{t}");
        assert!(t.contains("for: tidy Started: never\n"));
        assert!(t.contains("\n  | 1970-01-01 00:00:01  YOU ALLOWED"));
        assert!(!t.contains('\u{202e}') && t.contains("cannot be read"));
        assert_eq!(date(951_782_400), "2000-02-29 00:00:00");
    }
}
