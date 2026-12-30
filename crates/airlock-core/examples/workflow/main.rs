//! How long an agent takes to browse: one workflow of single steps through the tools,
//! over an encyclopedia, a repository, a shop, a blog and documentation. A step that does
//! not bring back what it should counts as a failure.
//!
//! cargo run --release --example workflow -p airlock-core -- local
//! cargo run --release --example workflow -p airlock-core -- live
//! workflow compare local 5 old.exe new.exe     (alternates between the two)
//!
//! `local` runs against a server in this process with fixed delays, `live` against public
//! sites: run that rarely. With `--steps`, shows where the time of each step went. With
//! `--probe`, reads the page all the time to tell which requests changed its text, marked
//! with a star; that makes the run itself slower.

mod site;
mod steps;
mod trace;

use std::collections::{BTreeMap, HashSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use airlock_core::vault::{Key, KeyStore, Result as VaultResult};
use airlock_core::{Engine, EngineConfig, Toolbox, VaultConfig};
use serde_json::{Value, json};
use steps::{Do, Step};

/// The history is kept as usual, but not in the user's vault.
struct FixedKey;
impl KeyStore for FixedKey {
    fn load(&self, _: &str) -> VaultResult<Option<Key>> {
        Ok(Some(Key::new([7; 32])))
    }
    fn store(&self, _: &str, _: &Key) -> VaultResult<()> {
        Ok(())
    }
    fn forget(&self, _: &str) -> VaultResult<()> {
        Ok(())
    }
}

struct Agent {
    tools: Toolbox,
    session: String,
    /// Answers so far, latest last: refs are looked up in what the agent has seen.
    seen: Vec<String>,
    port: u16,
}

impl Agent {
    fn find(&self, what: &str) -> Result<String, String> {
        for text in self.seen.iter().rev() {
            if let Some(at) = text.find(what)
                && let Some(open) = text[..at].rfind('[')
            {
                let r = text[open + 1..].split(' ').next().unwrap_or_default();
                return Ok(r.to_string());
            }
        }
        Err(format!("nothing on the page looks like {what}"))
    }

    fn call_for(&self, act: &Do) -> Result<(&'static str, Value), String> {
        let one = |v: Value| ("act", json!({ "session": self.session, "steps": [v] }));
        let url = |u: &str| u.replace("PORT", &self.port.to_string());
        let look = |mut v: Value| {
            v["session"] = self.session.as_str().into();
            ("observe", v)
        };
        Ok(match act {
            Do::Open => ("open_session", json!({ "goal": "browse" })),
            Do::Close => ("close_session", json!({ "session": self.session })),
            Do::Go(u) => one(json!({ "action": "navigate", "url": url(u) })),
            Do::GoInTab(u) => one(json!({ "action": "navigate", "url": url(u), "new_tab": true })),
            Do::Click(e) => one(json!({ "action": "click", "ref": self.find(e)? })),
            Do::Type(e, text, submit) => one(
                json!({ "action": "type", "ref": self.find(e)?, "text": text, "submit": submit }),
            ),
            Do::Select(e, v) => {
                one(json!({ "action": "select", "ref": self.find(e)?, "values": [v] }))
            }
            Do::Check(e) => one(json!({ "action": "check", "ref": self.find(e)? })),
            Do::Hover(e) => one(json!({ "action": "hover", "ref": self.find(e)? })),
            Do::Press(k) => one(json!({ "action": "press", "key": k })),
            Do::Scroll(d) => one(json!({ "action": "scroll", "direction": d })),
            Do::Wait(t) => one(json!({ "action": "wait", "text": t })),
            Do::Back => one(json!({ "action": "back" })),
            Do::Forward => one(json!({ "action": "forward" })),
            Do::Reload => one(json!({ "action": "reload" })),
            Do::Switch(t) => one(json!({ "action": "switch_tab", "tab": t })),
            Do::CloseTab => one(json!({ "action": "close_tab" })),
            Do::Read => look(json!({})),
            Do::Find(q) => look(json!({ "find": q })),
            Do::Network(f) => look(json!({ "mode": "network", "find": f })),
        })
    }

    async fn run(&mut self, step: &Step) -> (Duration, String, Option<String>) {
        let (tool, args) = match self.call_for(&step.act) {
            Ok(c) => c,
            Err(e) => return (Duration::ZERO, String::new(), Some(e)),
        };
        let start = Instant::now();
        let out = self.tools.call(tool, args).await.expect("a known tool");
        let took = start.elapsed();
        let text = out.as_text();
        if let Some(id) = text.strip_prefix("session: ") {
            self.session = id.lines().next().unwrap_or_default().to_string();
        }
        let missing = step.want.iter().find(|w| !text.contains(**w));
        let wrong = if out.is_error {
            Some(format!("failed: {}", text.lines().next().unwrap_or("")))
        } else {
            missing.map(|w| format!("{w:?} is missing"))
        };
        self.seen.push(text.clone());
        (took, text, wrong)
    }
}

/// Runs the workflow once.
async fn run(which: &str, show: bool, only: &[usize]) -> Value {
    let (steps, port) = match which {
        "local" => (steps::LOCAL, site::serve().await),
        _ => (steps::LIVE, 0),
    };
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(EngineConfig {
        vault: VaultConfig {
            dir: dir.path().join("vault"),
            keys: Arc::new(FixedKey),
        },
        downloads_dir: dir.path().join("downloads"),
        private_hosts: site::HOSTS.iter().map(|h| h.to_string()).collect(),
        ..Default::default()
    });
    engine.warm_up().await.unwrap();
    // The app has its browser and a session ready long before an agent comes.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let mut a = Agent {
        tools: Toolbox::new(engine.clone()),
        session: String::new(),
        seen: Vec::new(),
        port,
    };
    let mut rows = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        if !only.is_empty() && !only.contains(&i) {
            continue;
        }
        let start = Instant::now();
        let (took, text, wrong) = a.run(step).await;
        let (parts, requests) = trace::since(start);
        let ms = took.as_secs_f64() * 1e3;
        if let Some(w) = &wrong {
            eprintln!("{i:>3} {}: {w}", step.name());
        }
        if show {
            print!("{i:>3} {ms:>7.0} ms  {:<44}", clip(&step.name(), 44));
            let get = |k: &str| parts.get(k).copied().unwrap_or(0.0);
            print!(" net {:.0}", get("network"));
            for k in trace::PARTS.iter().filter(|k| get(k) >= 1.0) {
                print!(" {k} {:.0}", get(k));
            }
            println!();
            let took = |r: &Value| r["to"].as_f64().unwrap() - r["from"].as_f64().unwrap();
            let mut slow: Vec<_> = requests.iter().filter(|r| r["waited"] == true).collect();
            slow.sort_by(|a, b| took(b).total_cmp(&took(a)));
            for r in slow.into_iter().take(4).filter(|r| took(r) > 150.0) {
                let changed = if r["changed"] == true { "*" } else { " " };
                let (kind, url) = (r["kind"].as_str().unwrap(), r["url"].as_str().unwrap());
                println!(
                    "{:>14} {:>5.0} ms{changed}{kind} {}",
                    "",
                    took(r),
                    clip(url, 110)
                );
            }
        }
        rows.push(json!({
            "name": step.name(), "kind": step.kind(), "ms": ms, "wrong": wrong,
            "parts": parts, "requests": requests, "text": text,
        }));
    }
    engine.shutdown().await;
    json!(rows)
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    match v.len() {
        0 => 0.0,
        n if n % 2 == 1 => v[n / 2],
        n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
    }
}

fn rows(run: &Value) -> impl Iterator<Item = &Value> {
    run.as_array().into_iter().flatten()
}

fn total(run: &Value) -> f64 {
    rows(run).filter_map(|r| r["ms"].as_f64()).sum()
}

fn failures(run: &Value) -> usize {
    rows(run).filter(|r| !r["wrong"].is_null()).count()
}

/// Sum over a run of something, by kind of step.
fn by_kind(run: &Value, f: impl Fn(&Value) -> f64) -> BTreeMap<String, f64> {
    let mut m = BTreeMap::new();
    for r in rows(run) {
        *m.entry(r["kind"].as_str().unwrap().to_string())
            .or_insert(0.0) += f(r);
    }
    m
}

/// The lines of an answer without what differs from run to run.
fn lines(text: &str) -> HashSet<String> {
    text.lines()
        .filter(|l| !l.contains("page untrusted") && !l.contains("</page id"))
        .filter(|l| !l.starts_with("session: ") && !l.starts_with("focused: "))
        .map(|l| {
            let mut out = String::new();
            for (i, part) in l.split('[').enumerate() {
                let (r, rest) = part.split_once(' ').unwrap_or(("", part));
                let is_ref = i > 0 && r.ends_with(|c: char| c.is_ascii_digit());
                out += if is_ref { rest } else { part };
            }
            out
        })
        .collect()
}

fn compare(which: &str, n: usize, exes: &[String]) -> bool {
    let dir = tempfile::tempdir().unwrap();
    let mut runs: Vec<Vec<Value>> = vec![vec![]; exes.len()];
    for i in 0..n {
        let mut order: Vec<usize> = (0..exes.len()).collect();
        if i % 2 == 1 {
            order.reverse();
        }
        for k in order {
            let to = dir.path().join("run.json");
            let done = std::process::Command::new(&exes[k])
                .args([which, "--json"])
                .arg(&to)
                .stdout(std::process::Stdio::null())
                .status();
            assert!(done.is_ok(), "cannot run {}", exes[k]);
            let run: Value = serde_json::from_slice(&std::fs::read(&to).unwrap()).unwrap();
            println!(
                "run {i} {} {:>8.0} ms, {} failures",
                exes[k],
                total(&run),
                failures(&run)
            );
            runs[k].push(run);
        }
    }
    println!();
    let base = median(runs[0].iter().map(total).collect());
    for (exe, runs) in exes.iter().zip(&runs) {
        let mut t: Vec<f64> = runs.iter().map(total).collect();
        t.sort_by(f64::total_cmp);
        let net = |r: &Value| r["parts"]["network"].as_f64().unwrap_or(0.0);
        let net = median(runs.iter().map(|r| rows(r).map(net).sum()).collect());
        println!(
            "{exe}: median {:.0} ms ({:.0} to {:.0}, n={}), {:.1} % less; network {net:.0} ms",
            median(t.clone()),
            t[0],
            t[t.len() - 1],
            t.len(),
            (1.0 - median(t.clone()) / base) * 100.0
        );
    }
    let over = |runs: &[Value], f: &dyn Fn(&Value) -> f64| {
        let all: Vec<_> = runs.iter().map(|r| by_kind(r, f)).collect();
        let kinds: Vec<String> = all[0].keys().cloned().collect();
        kinds
            .into_iter()
            .map(|k| {
                let v = all.iter().map(|m| m[&k]).collect();
                (k, median(v))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let counts = over(&runs[0], &|_| 1.0);
    let ms = |r: &Value| r["ms"].as_f64().unwrap();
    let times: Vec<_> = runs.iter().map(|r| over(r, &ms)).collect();
    println!("\nmean per step, ms (median of the runs)");
    for (kind, count) in &counts {
        print!("{kind:<20} n={count:<3}");
        for t in &times {
            print!(" {:>8.0}", t[kind] / count);
        }
        println!(
            "   {:>5.1} % less",
            (1.0 - times[times.len() - 1][kind] / times[0][kind]) * 100.0
        );
    }
    println!("\nwhere the time goes, ms per run (median)");
    for p in trace::PARTS.iter().chain(&[
        "cdp count",
        "egress.dns",
        "egress.dial",
        "egress.dial count",
    ]) {
        print!("{p:<20}");
        for r in &runs {
            let part = |s: &Value| s["parts"][p].as_f64().unwrap_or(0.0);
            print!(
                " {:>8.0}",
                median(r.iter().map(|r| rows(r).map(part).sum()).collect())
            );
        }
        println!();
    }
    // What the first one read in every run has to be in every run of the others too.
    let mut same = true;
    println!("\nlines that every run of the first brought back and another did not");
    for (exe, others) in exes.iter().zip(&runs).skip(1) {
        for i in 0..rows(&runs[0][0]).count() {
            let read = |r: &Value| lines(r[i]["text"].as_str().unwrap_or_default());
            let mut always = read(&runs[0][0]);
            for r in &runs[0][1..] {
                let now = read(r);
                always.retain(|l| now.contains(l));
            }
            for (k, r) in others.iter().enumerate() {
                let now = read(r);
                let gone: Vec<_> = always.iter().filter(|l| !now.contains(*l)).collect();
                if !gone.is_empty() {
                    same = false;
                    println!(
                        "{exe} run {k} step {i} ({}): {} of {}, such as {:?}",
                        r[i]["name"].as_str().unwrap(),
                        gone.len(),
                        always.len(),
                        clip(gone[0], 100)
                    );
                }
            }
        }
    }
    same && runs.iter().flatten().all(|r| failures(r) == 0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    if arg(0) == "compare" {
        let ok = compare(arg(1), arg(2).parse().unwrap(), &args[3..]);
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if !matches!(arg(0), "local" | "live") {
        eprintln!(
            "workflow local|live [--steps] [--probe] [--only 0,1,2] [--json FILE], or: workflow compare local|live RUNS EXE EXE…"
        );
        return ExitCode::FAILURE;
    }
    trace::install(args.iter().any(|a| a == "--probe"));
    let show = args.iter().any(|a| a == "--steps");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let only = args.iter().position(|a| a == "--only");
    let only: Vec<usize> = only.map_or(vec![], |i| {
        let all = arg(i + 1).split(',').map(|n| n.parse().expect("a step"));
        all.collect()
    });
    let result = rt.block_on(run(arg(0), show, &only));
    if let Some(i) = args.iter().position(|a| a == "--json") {
        std::fs::write(arg(i + 1), result.to_string()).unwrap();
    }
    let sum = |k: &str| -> f64 { rows(&result).filter_map(|r| r["parts"][k].as_f64()).sum() };
    if sum(trace::SPLIT[4]) > 0.0 {
        for k in trace::SPLIT.iter().chain(&["text complete"]) {
            println!("{k:<32} {:>7.0} ms", sum(k));
        }
    }
    println!(
        "{} steps, {:.0} ms, {} failures",
        rows(&result).count(),
        total(&result),
        failures(&result)
    );
    if failures(&result) == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
