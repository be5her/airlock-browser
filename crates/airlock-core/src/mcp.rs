//! Model Context Protocol server over any byte stream (newline-delimited JSON-RPC).

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{AbortHandle, JoinSet};

use crate::tools::{INSTRUCTIONS, Toolbox};

/// Newest first; the first is offered when the client asks for something unknown.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_MESSAGE: u64 = 4 * 1024 * 1024;
const MAX_CONCURRENT_CALLS: usize = 32;
/// How long answers may still take after the client has said its last word.
const DRAIN: std::time::Duration = std::time::Duration::from_secs(20);

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

fn reply(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Serves one client until it disconnects. Tool calls run concurrently, so a slow
/// page in one session does not hold up another.
pub async fn serve<R, W>(tools: Arc<Toolbox>, reader: R, writer: W) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::channel::<Value>(64);
    let out = tokio::spawn(async move {
        let mut writer = writer;
        while let Some(msg) = rx.recv().await {
            let mut line = msg.to_string();
            line.push('\n');
            if writer.write_all(line.as_bytes()).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut reader = BufReader::new(reader);
    let mut calls = JoinSet::new();
    let slots = Arc::new(Semaphore::new(MAX_CONCURRENT_CALLS));
    let running: Arc<Mutex<HashMap<String, AbortHandle>>> = Arc::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut reader)
            .take(MAX_MESSAGE)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 {
            break;
        }
        if line.last() != Some(&b'\n') && n as u64 == MAX_MESSAGE {
            let _ = tx
                .send(failure(&Value::Null, INVALID_REQUEST, "message too large"))
                .await;
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let msg: Value = match serde_json::from_slice(&line) {
            Ok(m) => m,
            Err(_) => {
                let _ = tx
                    .send(failure(&Value::Null, PARSE_ERROR, "invalid JSON"))
                    .await;
                continue;
            }
        };
        while calls.try_join_next().is_some() {}

        if msg.is_array() || msg.get("id").is_some_and(Value::is_null) {
            let why = "batches and null ids are not supported";
            let _ = tx.send(failure(&Value::Null, INVALID_REQUEST, why)).await;
            continue;
        }
        let Some(method) = msg["method"].as_str() else {
            // A response to something we never asked.
            continue;
        };
        let params = &msg["params"];
        let Some(id) = msg.get("id").filter(|i| i.is_string() || i.is_number()) else {
            if method == "airlock/end" {
                break;
            }
            if method == "notifications/cancelled" {
                let key = params["requestId"].to_string();
                if let Some(h) = running.lock().remove(&key) {
                    h.abort();
                }
            }
            continue;
        };
        let answer = match method {
            "initialize" => {
                tools.introduce(&params["clientInfo"]);
                let asked = params["protocolVersion"].as_str().unwrap_or_default();
                let version = VERSIONS
                    .iter()
                    .find(|v| **v == asked)
                    .unwrap_or(&VERSIONS[0]);
                reply(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "airlock", "title": "Airlock", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": INSTRUCTIONS,
                    }),
                )
            }
            "ping" => reply(id, json!({})),
            "tools/list" => reply(id, json!({ "tools": tools.definitions() })),
            "tools/call" => {
                let Some(name) = params["name"].as_str().map(str::to_string) else {
                    let _ = tx
                        .send(failure(id, INVALID_PARAMS, "missing tool name"))
                        .await;
                    continue;
                };
                let input = params["arguments"].clone();
                let (id, key) = (id.clone(), id.to_string());
                let (tools, tx, slots) = (tools.clone(), tx.clone(), slots.clone());
                let (running2, key2) = (running.clone(), key.clone());
                // Held until the handle is stored, so the task cannot remove its
                // entry before it exists.
                let mut table = running.lock();
                let handle = calls.spawn(async move {
                    let _slot = slots.acquire().await;
                    let msg = match tools.call(&name, input).await {
                        Some(o) => {
                            reply(&id, json!({ "content": o.content, "isError": o.is_error }))
                        }
                        None => failure(&id, INVALID_PARAMS, &format!("unknown tool {name:?}")),
                    };
                    running2.lock().remove(&key2);
                    let _ = tx.send(msg).await;
                });
                table.insert(key, handle);
                continue;
            }
            _ => failure(id, METHOD_NOT_FOUND, &format!("unknown method {method:?}")),
        };
        if tx.send(answer).await.is_err() {
            break;
        }
    }
    // The client may close stdin right after its last request; let answers out.
    let _ = tokio::time::timeout(DRAIN, async { while calls.join_next().await.is_some() {} }).await;
    calls.shutdown().await;
    drop(tx);
    let _ = out.await;
    Ok(())
}
