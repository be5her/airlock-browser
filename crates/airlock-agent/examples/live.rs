//! Does one small task with a model of a real provider, on a made-up page on this computer.
//! It costs a few cents at most, and shows whether a provider still works the way Airlock
//! talks to it:
//!
//! `cargo run --example live -p airlock-agent -- <anthropic|responses|interactions|chat> <file with the key> <model> [address]`
//!
//! Without a model it only lists the ones that the key gives access to.

#[path = "../../airlock-core/tests/support/mod.rs"]
mod support;

use airlock_agent::wire::{Client, Endpoint, address};
use airlock_agent::{Order, State, Tasks};
use airlock_core::approvals::Approvals;
use airlock_core::vault::Guard;
use airlock_core::vault::providers::{Choice, Model, Provider, Wire};
use airlock_core::{Engine, EngineConfig};
use support::{html, site, test_config};

const SHOP: &str = "<h1>Office shop</h1><ul><li>Pens, box of 20</li><li>Paper, box of 500</li></ul>
<form method=post action=/order><label>What <select name=what><option>Pens<option>Paper</select></label>
<label>How many boxes <input name=boxes></label><label>Note <input name=note></label>
<button>Put on the list</button></form>";

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let wire = match arg(0) {
        Some("anthropic") => Wire::Anthropic,
        Some("responses") => Wire::Responses,
        Some("interactions") => Wire::Interactions,
        Some("chat") => Wire::Chat,
        _ => panic!("which protocol?"),
    };
    // From a file, since other programs can read the arguments.
    let key = std::fs::read_to_string(arg(1).expect("a file with the key")).unwrap();
    let key = key.trim().to_string();
    let url = address(wire, arg(3).unwrap_or_default()).unwrap();
    let e = Endpoint {
        wire,
        url: url.clone(),
        key: Some(key.clone().into()),
    };
    let models = match Client::new().models(&e).await {
        Ok(m) => m,
        Err(t) => return println!("NO MODELS {t:?}"),
    };
    let Some(id) = arg(2) else {
        for m in models {
            println!("{} ({})", m.id, m.name);
        }
        return;
    };
    let model = models.iter().find(|m| m.id == id).cloned();
    println!("{} models, this one: {model:?}", models.len());

    let shop = site(|r| match r.method.as_str() {
        "POST" => html("<h1>Thank you</h1><p>It is on the list, number 4711.</p>"),
        _ => html(SHOP),
    })
    .await;
    let approvals = Approvals::new();
    let _there = approvals.listen();
    let engine = Engine::new(EngineConfig {
        approvals,
        ..test_config()
    });
    let p = Provider {
        id: String::new(),
        name: "Live".into(),
        wire,
        url,
        models: vec![model.unwrap_or(Model {
            id: id.into(),
            name: id.into(),
            window: None,
            output: None,
            sees: None,
        })],
        key_end: None,
        created: 0,
        spent: None,
    };
    let vault = engine.vault().await.unwrap();
    let p = vault.set_provider(p, Some(&key)).unwrap();
    let tasks = Tasks::new(engine.clone());
    let order = Order {
        text:
            "Put 3 boxes of paper on the list, with the note “für Zoë”. Tell me the number it gets."
                .into(),
        account: None,
        copy: false,
        guard: Guard::Sensitive,
        model: Choice {
            provider: p.id,
            model: id.into(),
        },
        url: Some(shop.url("app", "/")),
        files: vec![],
    };
    let task = tasks
        .start(order, "Friday, 1 May 2026, 10:00")
        .await
        .unwrap();
    wait(&tasks, &task).await;
    // Its own answers go back to it, in the form of the provider.
    let more = "Which articles did the shop have? Take a screenshot of it as well before you answer, and tell me the color of the page.";
    tasks
        .tell(&task, more, "Friday, 1 May 2026, 10:05")
        .await
        .unwrap();
    wait(&tasks, &task).await;

    let view = tasks.view(&task, 0).await.unwrap();
    let lines = serde_json::to_string_pretty(&view.lines).unwrap();
    println!("{lines}");
    let head = &view.status.head;
    println!(
        "{} / {}, {:?}, {:?}",
        head.name, head.short, head.usage, head.cost
    );
    // The page is opened again for the second question, which orders nothing.
    let mut sent = shop.hits("/order");
    sent.retain(|r| r.method == "POST");
    println!(
        "order: {:?}",
        sent.iter().map(|r| &r.body).collect::<Vec<_>>()
    );
    let right = sent.len() == 1
        && sent[0]
            .body
            .contains("what=Paper&boxes=3&note=f%C3%BCr+Zo%C3%AB")
        && lines.contains("4711")
        && !lines.contains(&key);
    println!("{}", if right { "WORKS" } else { "DOES NOT WORK" });
    engine.shutdown().await;
}

async fn wait(tasks: &Tasks, id: &str) {
    let mut changed = tasks.changed();
    loop {
        let all = tasks.list();
        let s = all.iter().find(|t| t.head.id == id).unwrap();
        let rests = matches!(s.head.state, State::Idle | State::Stopped { .. });
        if !s.live || rests && s.waiting.is_empty() {
            return;
        }
        changed.changed().await.unwrap();
    }
}
