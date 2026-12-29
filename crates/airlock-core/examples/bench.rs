//! Latency of the operations agents wait on. `cargo run --release --example bench`

use std::time::{Duration, Instant};

use airlock_core::vault::{Key, KeyStore, Result};
use airlock_core::{Engine, EngineConfig, Toolbox, VaultConfig};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The history is kept as usual, but not in the user's vault.
struct FixedKey;
impl KeyStore for FixedKey {
    fn load(&self, _: &str) -> Result<Option<Key>> {
        Ok(Some(Key::new([7; 32])))
    }
    fn store(&self, _: &str, _: &Key) -> Result<()> {
        Ok(())
    }
    fn forget(&self, _: &str) -> Result<()> {
        Ok(())
    }
}

fn page() -> String {
    let rows: String = (0..1500)
        .map(|i| format!("<tr><td>{i}</td><td><a href=/item/{i}>Item number {i}</a></td><td>${i}.00</td><td><button onclick=\"this.textContent='Added'\">Add</button></td></tr>"))
        .collect();
    format!("<!doctype html><title>Bench</title><table>{rows}</table>")
}

async fn serve() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let body = page();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let body = body.clone();
            tokio::spawn(async move {
                let mut b = [0u8; 4096];
                let _ = s.read(&mut b).await;
                let _ = s
                    .write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes())
                    .await;
            });
        }
    });
    port
}

fn report(name: &str, mut t: Vec<Duration>) {
    t.sort();
    println!(
        "{name:<34} median {:>7.1} ms   p90 {:>7.1} ms   n={}",
        t[t.len() / 2].as_secs_f64() * 1e3,
        t[t.len() * 9 / 10].as_secs_f64() * 1e3,
        t.len()
    );
}

#[tokio::main]
async fn main() {
    let url = format!("http://bench.localhost:{}/", serve().await);
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(EngineConfig {
        vault: VaultConfig {
            dir: dir.path().join("vault"),
            keys: std::sync::Arc::new(FixedKey),
        },
        private_hosts: vec!["bench.localhost".into()],
        warm_sessions: 2,
        history_days: if std::env::args().any(|a| a == "--no-history") {
            0
        } else {
            30
        },
        ..Default::default()
    });
    let t = Instant::now();
    engine.warm_up().await.unwrap();
    report("browser start", vec![t.elapsed()]);
    let tools = Toolbox::new(engine.clone());

    let (mut open, mut nav, mut observe, mut click) = (vec![], vec![], vec![], vec![]);
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let t = Instant::now();
        let r = tools
            .call("open_session", json!({}))
            .await
            .unwrap()
            .as_text();
        open.push(t.elapsed());
        let s = r.trim().strip_prefix("session: ").unwrap().to_string();

        let t = Instant::now();
        let r = tools
            .call(
                "act",
                json!({ "session": s, "steps": [{ "action": "navigate", "url": url }] }),
            )
            .await
            .unwrap();
        nav.push(t.elapsed());
        assert!(!r.is_error, "{}", r.as_text());

        let mut text = String::new();
        for _ in 0..5 {
            let t = Instant::now();
            text = tools
                .call("observe", json!({ "session": s }))
                .await
                .unwrap()
                .as_text();
            observe.push(t.elapsed());
        }
        for (i, r) in text
            .split('[')
            .filter(|x| x.contains("button \"Add\""))
            .take(5)
            .enumerate()
        {
            let r = r.split(' ').next().unwrap();
            let t = Instant::now();
            let o = tools
                .call(
                    "act",
                    json!({ "session": s, "steps": [{ "action": "click", "ref": r }] }),
                )
                .await
                .unwrap();
            click.push(t.elapsed());
            assert!(o.as_text().contains("Added"), "{i}: {}", o.as_text());
        }
        tools.call("close_session", json!({ "session": s })).await;
    }
    report("open session (warm)", open);
    report("navigate + read (1500-row table)", nav);
    report("observe (1500-row table)", observe);
    report("click + settle + diff", click);
    engine.shutdown().await;
}
