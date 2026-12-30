//! `airlock history`: what agents did, and whether anybody has changed the record.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use airlock_core::approvals::Outcome;
use airlock_core::history::{Event, PastSession};
use airlock_core::vault::journal::Health;
use airlock_core::{Code, Engine, EngineConfig, Error, Result};
use clap::Subcommand;

#[derive(Subcommand)]
pub enum HistoryCommand {
    /// List the sessions of agents, latest first.
    List,
    /// Show step by step what happened in a session.
    Show {
        /// As listed. Its first letters are enough.
        id: String,
    },
    /// Check that no record was changed since it was written.
    Verify,
    /// Delete the records of all closed sessions.
    Clear,
}

/// Pages must not be able to send commands to the terminal, or to reorder what stands
/// around their words.
fn plain(s: &str) -> String {
    s.chars()
        .filter(|c| {
            matches!(c, '\n' | '\t')
                || !(c.is_control()
                    || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        })
        .collect()
}

fn ago(at: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let s = now.map_or(0, |n| n.as_secs()).saturating_sub(at);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86400),
    }
}

fn health(h: &Health) -> String {
    match h {
        Health::Whole => "complete and unchanged".into(),
        Health::Open => "unchanged so far, still open".into(),
        Health::CutShort => "ended without being closed; its last steps may be missing".to_string(),
        Health::Altered(why) => format!("CHANGED SINCE IT WAS WRITTEN: {why}"),
    }
}

fn title(p: &PastSession) -> String {
    let a = &p.about;
    let account = match &a.account {
        Some(n) if a.copy => format!("{n} (read-only copy)"),
        Some(n) => n.clone(),
        None => "no account".into(),
    };
    let goal = match a.goal.as_str() {
        "" => a.url.as_deref().unwrap_or_default(),
        g => g,
    };
    let open = if p.open { "  (open)" } else { "" };
    plain(&format!(
        "{}  {:<10} {account:<24} {goal}{open}",
        &p.name[..8],
        ago(p.at)
    ))
    .replace('\n', " ")
}

fn indent(text: &str) -> String {
    let lines = text.lines().map(|l| format!("{l}\n"));
    lines.collect()
}

fn tell(e: &Event) -> String {
    match e {
        Event::Act { steps } => format!("did    {}", steps.join("\n")),
        Event::Look { what } => format!("looked {what}"),
        Event::Saw {
            text,
            failed,
            image,
        } => format!(
            "{}{}\n{}",
            if *failed { "failed" } else { "saw" },
            image.as_ref().map_or("", |_| "    (a screenshot)"),
            indent(text).trim_end_matches('\n')
        ),
        Event::Asked {
            action,
            host,
            page,
            message,
            files,
            ..
        } => {
            let mut s = format!("ASKED  {action} {:?} on {host}", page.label);
            if let Some(m) = message {
                s += &format!("\nthe agent writes: {m}");
            }
            for (k, v) in &page.fields {
                s += &format!("\n{k}: {v}");
            }
            for f in files {
                s += &format!("\nfile: {f}");
            }
            s
        }
        Event::Answered {
            outcome, lasting, ..
        } => match outcome {
            Outcome::Allowed if *lasting => "ANSWER allowed for the whole session".into(),
            Outcome::Allowed => "ANSWER allowed once".into(),
            Outcome::Denied => "ANSWER not allowed".into(),
            Outcome::Unanswered | Outcome::NobodyThere => "ANSWER none yet".into(),
        },
        Event::Passed { what, why, .. } => format!("sent   {what} ({why})"),
        Event::Blocked { what, why } => format!("STOPPED {what} ({why})"),
        Event::TookOver => "the user took over".into(),
        Event::GaveBack => "the user gave the page back".into(),
        Event::Paused => "the user paused the agent".into(),
        Event::WentOn => "the user let the agent go on".into(),
        Event::Told { text } => format!("the user wrote: {text}"),
        Event::Said { text } => format!("the agent wrote: {text}"),
        Event::SignedIn { error: None } => "signed in with the stored login".into(),
        Event::SignedIn { error: Some(e) } => format!("signing in with the stored login: {e}"),
        Event::Closed { why } => format!("closed ({why})"),
    }
}

async fn find(engine: &Arc<Engine>, id: &str) -> Result<PastSession> {
    let all = engine.history().await?.sessions;
    let mut hits = all.into_iter().filter(|p| p.name.starts_with(id));
    match (hits.next(), hits.next()) {
        (Some(p), None) => Ok(p),
        (None, _) => Err(Error::new(Code::BadRequest, "there is no such session")),
        _ => Err(Error::new(
            Code::BadRequest,
            "more than one starts like that",
        )),
    }
}

/// Returns false if something was tampered with.
pub async fn run(cmd: HistoryCommand, cfg: EngineConfig) -> Result<bool> {
    let engine = Engine::new(cfg);
    crate::account::unlock(&engine).await?;
    let h = engine.history().await?;
    let mut sound = true;
    if let Some(t) = &h.trouble {
        eprintln!(
            "The list of sessions was changed since it was written: {}.",
            t.what
        );
        sound = false;
    }
    match cmd {
        HistoryCommand::List => {
            if h.sessions.is_empty() {
                println!("There is no history.");
            }
            for p in &h.sessions {
                println!("{}", title(p));
            }
            sound = true;
        }
        HistoryCommand::Show { id } => {
            let p = find(&engine, &id).await?;
            let r = engine.past_session(&p.name).await?;
            println!("{}\n{}\n", title(&p), health(&r.health));
            let start = r.entries.iter().flatten().next().map_or(0, |e| e.at);
            for e in &r.entries {
                let Some(e) = e else {
                    println!("  ??:??  (this was changed and cannot be read)");
                    continue;
                };
                let s = e.at.saturating_sub(start) / 1000;
                // With a mark, so that no text in it can pass for a line of its own.
                let text = plain(&tell(&e.event)).replace('\n', "\n         | ");
                println!("  {:02}:{:02}  {text}", s / 60, s % 60);
            }
            sound &= !matches!(r.health, Health::Altered(_));
        }
        HistoryCommand::Verify => {
            let bad = engine.check_history().await?;
            for (name, h) in &bad {
                println!("{}  {}", &name[..8], health(h));
                sound &= !matches!(h, Health::Altered(_));
            }
            let open = h.sessions.iter().filter(|p| p.open).count();
            println!(
                "{} sessions, {} complete and unchanged, {open} still open.",
                h.sessions.len(),
                h.sessions.len().saturating_sub(bad.len() + open)
            );
        }
        HistoryCommand::Clear => {
            engine.clear_history().await?;
            println!("Deleted.");
            sound = true;
        }
    }
    Ok(sound)
}
