//! How long opening a signed-in session takes: `cargo run --release --example account_bench`

use std::sync::Arc;
use std::time::Instant;

use airlock_core::vault::{Key, KeyStore, Result};
use airlock_core::{Engine, EngineConfig, OpenOptions, VaultConfig};
use serde_json::{Value, json};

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

#[tokio::main]
async fn main() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(EngineConfig {
        vault: VaultConfig {
            dir: dir.path().join("vault"),
            keys: Arc::new(FixedKey),
        },
        ..Default::default()
    });
    let vault = engine.vault().await.unwrap();
    vault
        .add("a", "https://example.com/", vec!["example.com".into()])
        .unwrap();
    let cookies: Vec<Value> = (0..40)
        .map(|i| json!({ "name": format!("c{i}"), "value": "x".repeat(200), "domain": ".example.com", "path": "/", "secure": true, "session": true }))
        .collect();
    let local: Vec<_> = (0..50)
        .map(|i| (format!("k{i}"), "v".repeat(2000)))
        .collect();
    let mut origins = json!({});
    for h in ["www", "api", "auth"] {
        origins[format!("https://{h}.example.com")] =
            json!({ "local": local, "session": [["s", "1"]], "idb": [] });
    }
    let state = json!({ "cookies": cookies, "origins": origins });
    vault
        .lease("a")
        .unwrap()
        .store(state.to_string().as_bytes())
        .unwrap();
    engine.warm_up().await.unwrap();
    for _ in 0..5 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let t = Instant::now();
        let s = engine
            .open_session(OpenOptions {
                account: Some("a".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let open = t.elapsed();
        let t = Instant::now();
        engine.close_session(&s.id).await.unwrap();
        println!("open {open:?}   save and close {:?}", t.elapsed());
    }
    let t = Instant::now();
    engine.shutdown().await;
    println!("shutdown {:?}", t.elapsed());
}
