//! An AI provider on this computer. A test takes each request and decides what comes back,
//! piece by piece, so nothing depends on time.
#![allow(dead_code)]

use std::fmt::Write as _;

use airlock_agent::wire::Usage;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc};

pub const KEY: &str = "sk-test-0123456789abcdefghijklmnop";

enum Part {
    Bytes(Vec<u8>),
    End,
}

pub struct Fake {
    pub url: String,
    requests: Mutex<mpsc::UnboundedReceiver<Req>>,
}

/// A request that waits for its answer. The connection breaks if it is dropped.
pub struct Req {
    pub path: String,
    pub headers: String,
    pub body: Value,
    tx: mpsc::UnboundedSender<Part>,
}

async fn serve(mut s: TcpStream, seen: mpsc::UnboundedSender<Req>) -> Option<()> {
    let mut buf = Vec::new();
    let head = loop {
        if s.read_buf(&mut buf).await.ok()? == 0 {
            return None;
        }
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let headers = String::from_utf8_lossy(&buf[..head]).into_owned();
    let length = headers.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("content-length")
            .then(|| v.trim().parse::<usize>().ok())?
    });
    while buf.len() < head + length.unwrap_or(0) {
        if s.read_buf(&mut buf).await.ok()? == 0 {
            return None;
        }
    }
    let path = headers.split(' ').nth(1)?.to_string();
    let (tx, mut parts) = mpsc::unbounded_channel();
    let body = serde_json::from_slice(&buf[head..]).unwrap_or(Value::Null);
    seen.send(Req {
        path,
        headers,
        body,
        tx,
    })
    .ok()?;
    loop {
        tokio::select! {
            p = parts.recv() => match p? {
                Part::Bytes(b) => s.write_all(&b).await.ok()?,
                Part::End => break,
            },
            // Whoever asked has gone.
            n = s.read_buf(&mut buf) => if n.ok()? == 0 { return None },
        }
    }
    s.write_all(b"0\r\n\r\n").await.ok()?;
    s.shutdown().await.ok()
}

impl Fake {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                tokio::spawn(serve(s, tx.clone()));
            }
        });
        Self {
            url,
            requests: Mutex::new(rx),
        }
    }

    pub async fn next(&self) -> Req {
        self.requests.lock().await.recv().await.unwrap()
    }

    /// Whether a request has come that nobody has taken.
    pub async fn more(&self) -> bool {
        !self.requests.lock().await.is_empty()
    }
}

impl Req {
    fn head(&self, status: u16, headers: &[(&str, &str)]) {
        let mut h =
            format!("HTTP/1.1 {status} X\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n");
        for (k, v) in headers {
            let _ = write!(h, "{k}: {v}\r\n");
        }
        let _ = self.tx.send(Part::Bytes((h + "\r\n").into_bytes()));
    }

    fn raw(&self, text: &str) {
        let chunk = format!("{:x}\r\n{text}\r\n", text.len());
        let _ = self.tx.send(Part::Bytes(chunk.into_bytes()));
    }

    /// Answers with a whole document.
    pub fn send(self, status: u16, headers: &[(&str, &str)], body: &str) {
        self.head(status, headers);
        if !body.is_empty() {
            self.raw(body);
        }
        let _ = self.tx.send(Part::End);
    }

    pub fn json(self, status: u16, body: &Value) {
        self.send(
            status,
            &[("Content-Type", "application/json")],
            &body.to_string(),
        );
    }

    /// Begins a stream of events. More can follow until `end`.
    pub fn begin(&self) {
        self.head(200, &[("Content-Type", "text/event-stream")]);
    }

    pub fn event(&self, v: &Value) {
        self.raw(&format!("data: {v}\n\n"));
    }

    pub fn end(self) {
        let _ = self.tx.send(Part::End);
    }

    pub fn stream(self, events: &[Value]) {
        self.begin();
        events.iter().for_each(|e| self.event(e));
        self.end();
    }

    /// An answer as Anthropic would give it.
    pub fn answer(self, text: &str, calls: &[(&str, &str, Value)]) {
        self.stream(&answer(text, calls));
    }

    /// The error that Anthropic would give.
    pub fn error(self, status: u16, kind: &str, message: &str) {
        self.json(
            status,
            &json!({ "type": "error", "error": { "type": kind, "message": message } }),
        );
    }

    /// All that was said to the model last.
    pub fn last(&self) -> &Value {
        self.body["messages"].as_array().unwrap().last().unwrap()
    }

    pub fn last_text(&self) -> String {
        self.last().to_string()
    }
}

pub const USED: Usage = Usage {
    input: 100,
    cached: 1000,
    written: 10,
    output: 20,
};

pub fn answer(text: &str, calls: &[(&str, &str, Value)]) -> Vec<Value> {
    let mut e = vec![json!({ "type": "message_start", "message": { "usage": {
        "input_tokens": 100, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 10, "output_tokens": 1,
    } } })];
    let mut i = 0;
    if !text.is_empty() {
        e.push(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }));
        // In two pieces, as it would come.
        let half = text
            .char_indices()
            .nth(text.chars().count() / 2)
            .map_or(0, |(i, _)| i);
        for t in [&text[..half], &text[half..]] {
            e.push(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": t } }));
        }
        e.push(json!({ "type": "content_block_stop", "index": 0 }));
        i = 1;
    }
    for (id, name, input) in calls {
        e.push(json!({ "type": "content_block_start", "index": i, "content_block": { "type": "tool_use", "id": id, "name": name, "input": {} } }));
        let input = input
            .as_str()
            .map_or_else(|| input.to_string(), str::to_string);
        e.push(json!({ "type": "content_block_delta", "index": i, "delta": { "type": "input_json_delta", "partial_json": input } }));
        e.push(json!({ "type": "content_block_stop", "index": i }));
        i += 1;
    }
    let stop = if calls.is_empty() {
        "end_turn"
    } else {
        "tool_use"
    };
    e.push(json!({ "type": "message_delta", "delta": { "stop_reason": stop }, "usage": { "output_tokens": 20 } }));
    e.push(json!({ "type": "message_stop" }));
    e
}
