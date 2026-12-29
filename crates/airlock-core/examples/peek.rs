//! Shows what an agent sees: `cargo run --example peek -- https://example.com`

use std::time::Instant;

use airlock_core::{Engine, EngineConfig, Toolbox};
use serde_json::json;

#[tokio::main]
async fn main() {
    let engine = Engine::new(EngineConfig {
        history_days: 0,
        ..Default::default()
    });
    engine.warm_up().await.unwrap();
    let tools = Toolbox::new(engine.clone());
    for url in std::env::args().skip(1) {
        let t = Instant::now();
        let r = tools
            .call("open_session", json!({ "url": url }))
            .await
            .unwrap()
            .as_text();
        println!("##### {url} in {:?}, {} chars\n{r}", t.elapsed(), r.len());
    }
    engine.shutdown().await;
}
