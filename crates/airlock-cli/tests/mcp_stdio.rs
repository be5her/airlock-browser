//! Drives the real binary the way an MCP client does.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use airlock_core::{Engine, EngineConfig, link};
use serde_json::{Value, json};

#[test]
fn speaks_mcp_over_stdio() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_airlock"))
        .args(["mcp", "--standalone", "--no-history"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut ask = |msg: Value| -> Value {
        writeln!(stdin, "{msg}").unwrap();
        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap()
    };

    let r = ask(
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } } }),
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert!(
        r["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("untrusted")
    );

    let r = ask(json!({ "jsonrpc": "2.0", "id": "two", "method": "tools/list" }));
    assert_eq!(r["id"], "two");
    let names: Vec<_> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "open_session",
            "observe",
            "act",
            "list_accounts",
            "list_sessions",
            "close_session"
        ]
    );

    let r = ask(
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "open_session", "arguments": {} } }),
    );
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert!(
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("session: s")
    );

    let r = ask(
        json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "nope" } }),
    );
    assert_eq!(r["error"]["code"], -32602);
    let r = ask(json!({ "jsonrpc": "2.0", "id": 5, "method": "no/such" }));
    assert_eq!(r["error"]["code"], -32601);

    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn answers_requests_already_sent_when_stdin_closes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_airlock"))
        .args(["mcp", "--standalone", "--no-history"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "open_session", "arguments": {} } });
    writeln!(stdin, "{ask}").unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("session: s"));
}

/// One that does not create the user's vault for its history.
fn engine() -> std::sync::Arc<Engine> {
    Engine::new(EngineConfig {
        history_days: 0,
        ..Default::default()
    })
}

/// With the app running, `airlock mcp` only passes messages on to it.
#[test]
fn hands_over_to_the_app() {
    let home = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let engine = rt.block_on(async { engine() });
    let host = {
        let _in = rt.enter();
        link::host(engine.clone(), home.path()).unwrap()
    };
    let talk = |lines: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_airlock"))
            .arg("mcp")
            .env("AIRLOCK_HOME", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(lines.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let call = |id: u32, name: &str| json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": {} } });
    let out = talk(&format!("{}\n", call(1, "open_session")));
    assert!(out.contains("session: s"), "{out}");
    // It ran here, and what the client opened went with it.
    rt.block_on(async {
        assert!(engine.config().headless);
        for _ in 0..100 {
            if engine.sessions().await.is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the session outlived its client");
    });

    // Clients do not see each other's sessions.
    let s = rt
        .block_on(engine.open_session(Default::default()))
        .unwrap();
    let out = talk(&format!("{}\n", call(2, "list_sessions")));
    assert!(
        out.contains("no open sessions") && !out.contains(&s.id),
        "{out}"
    );

    // Without the token nobody gets in.
    let file = home.path().join("app.json");
    let address = std::fs::read_to_string(&file).unwrap();
    let token = address.split("\"token\":\"").nth(1).unwrap()[..32].to_string();
    std::fs::write(&file, address.replace(&token, &"0".repeat(32))).unwrap();
    assert!(rt.block_on(link::connect(home.path())).is_none());
    std::fs::write(&file, address).unwrap();
    assert!(rt.block_on(link::connect(home.path())).is_some());
    drop(host);
    assert!(!file.exists());
    rt.block_on(engine.shutdown());
}

/// The app may close and come back while an agent is connected.
#[test]
fn finds_the_app_again() {
    let home = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let engine = rt.block_on(async { engine() });
    let _in = rt.enter();
    let host = link::host(engine.clone(), home.path()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_airlock"))
        .arg("mcp")
        .env("AIRLOCK_HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let mut from = BufReader::new(child.stdout.take().unwrap());
    let mut hear = move || {
        let mut l = String::new();
        from.read_line(&mut l).unwrap();
        serde_json::from_str::<Value>(&l).unwrap()
    };
    let init = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } } });
    let call = |id: u32, name: &str, a: Value| json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": a } });
    writeln!(to, "{init}").unwrap();
    assert_eq!(hear()["id"], 0);
    writeln!(to, "{}", call(1, "open_session", json!({}))).unwrap();
    let r = hear()["result"]["content"][0]["text"].to_string();
    let sid = r
        .split("session: ")
        .nth(1)
        .unwrap()
        .split("\\n")
        .next()
        .unwrap()
        .to_string();

    // It goes away in the middle of a call, which gets an answer all the same.
    let long = json!({ "session": sid, "steps": [{ "action": "wait", "ms": 20000 }] });
    writeln!(to, "{}", call(2, "act", long)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    drop(host);
    let r = hear();
    assert!(
        r["id"] == 2 && r["error"]["message"].as_str().unwrap().contains("ended"),
        "{r}"
    );

    // Nobody is there, and then somebody is.
    let host = link::host(engine.clone(), home.path()).unwrap();
    writeln!(to, "{}", call(3, "list_sessions", json!({}))).unwrap();
    let r = hear();
    assert!(r["id"] == 3 && r["result"].is_object(), "{r}");
    drop(to);
    assert!(child.wait().unwrap().success());
    drop(host);
    rt.block_on(engine.shutdown());
}
