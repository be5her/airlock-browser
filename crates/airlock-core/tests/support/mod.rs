//! A tiny fixture web server and one shared engine for the whole test binary.
#![allow(dead_code)]

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use airlock_core::vault::{Key, KeyStore};
use airlock_core::{Engine, EngineConfig, OpenOptions, Step, ToolOutput, Toolbox, VaultConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{OnceCell, Semaphore};

static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
});

/// Runs a test on the shared runtime, with a ceiling so a hang fails loudly.
pub fn run<F: Future<Output = ()> + Send + 'static>(f: F) {
    RT.block_on(async move {
        tokio::time::timeout(Duration::from_secs(100), tokio::spawn(f))
            .await
            .expect("test timed out")
            .unwrap()
    });
}

/// For tests that start browsers of their own. More at once only slow each other down.
pub fn run_few<F: Future<Output = ()> + Send + 'static>(f: F) {
    static TURNS: Semaphore = Semaphore::const_new(4);
    let _turn = RT.block_on(TURNS.acquire()).unwrap();
    run(f);
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub host: String,
    pub headers: String,
    pub body: String,
}

type Handler = dyn Fn(&Request) -> Response + Send + Sync;

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub delay: Duration,
}

pub fn html(body: &str) -> Response {
    typed(
        "text/html; charset=utf-8",
        format!("<!doctype html><title>Fixture</title>{body}"),
    )
}

pub fn typed(mime: &str, body: impl Into<Vec<u8>>) -> Response {
    Response {
        status: 200,
        headers: vec![("Content-Type".into(), mime.into())],
        body: body.into(),
        delay: Duration::ZERO,
    }
}

impl Response {
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
    pub fn status(mut self, s: u16) -> Self {
        self.status = s;
        self
    }
    pub fn delay(mut self, ms: u64) -> Self {
        self.delay = Duration::from_millis(ms);
        self
    }
}

pub struct Site {
    pub port: u16,
    pub log: Arc<Mutex<Vec<Request>>>,
}

impl Site {
    pub fn url(&self, host: &str, path: &str) -> String {
        format!("http://{host}.localhost:{}{path}", self.port)
    }

    pub fn hits(&self, path: &str) -> Vec<Request> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.starts_with(path))
            .cloned()
            .collect()
    }

    /// Waits until a path was asked for this many times.
    pub async fn has(&self, path: &str, times: usize) {
        for _ in 0..100 {
            if self.hits(path).len() >= times {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(self.hits(path).len(), times, "{path}");
    }
}

pub async fn site(handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Site {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Arc<Mutex<Vec<Request>>> = Arc::default();
    let handler: Arc<Handler> = Arc::new(handler);
    let log2 = log.clone();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let (handler, log) = (handler.clone(), log2.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let head_end = loop {
                    if s.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                        return;
                    }
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let find = |name: &str| {
                    head.lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                        })
                        .unwrap_or_default()
                };
                let len: usize = find("content-length").parse().unwrap_or(0);
                while buf.len() < head_end + len {
                    if s.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                        return;
                    }
                }
                let mut first = head.split(' ');
                let req = Request {
                    method: first.next().unwrap_or_default().into(),
                    path: first.next().unwrap_or_default().into(),
                    host: find("host"),
                    body: String::from_utf8_lossy(&buf[head_end..]).into(),
                    headers: head.clone(),
                };
                log.lock().unwrap().push(req.clone());
                let r = handler(&req);
                tokio::time::sleep(r.delay).await;
                let mut out = format!("HTTP/1.1 {} X\r\n", r.status);
                for (k, v) in &r.headers {
                    out.push_str(&format!("{k}: {v}\r\n"));
                }
                out.push_str(&format!(
                    "Content-Length: {}\r\nConnection: close\r\n\r\n",
                    r.body.len()
                ));
                let _ = s.write_all(out.as_bytes()).await;
                let _ = s.write_all(&r.body).await;
            });
        }
    });
    Site { port, log }
}

/// Serves fixed HTML by path; anything else is a 404.
pub async fn pages(p: &[(&str, &str)]) -> Site {
    let map: HashMap<String, String> = p
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    site(move |r| {
        let path = r.path.split('?').next().unwrap_or_default();
        match map.get(path) {
            Some(b) => html(b),
            None => html("not found").status(404),
        }
    })
    .await
}

/// Stands in for the system credential store, which tests must not touch.
#[derive(Default)]
struct MemoryKeys(Mutex<HashMap<String, [u8; 32]>>);

impl KeyStore for MemoryKeys {
    fn load(&self, id: &str) -> airlock_core::vault::Result<Option<Key>> {
        Ok(self.0.lock().unwrap().get(id).map(|k| Key::new(*k)))
    }
    fn store(&self, id: &str, key: &Key) -> airlock_core::vault::Result<()> {
        self.0.lock().unwrap().insert(id.into(), **key);
        Ok(())
    }
    fn forget(&self, id: &str) -> airlock_core::vault::Result<()> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

pub fn test_vault() -> VaultConfig {
    static VAULT: LazyLock<VaultConfig> = LazyLock::new(|| {
        // Statics are never dropped, so earlier runs left theirs behind.
        for e in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
            let old = |m: std::fs::Metadata| m.modified().ok()?.elapsed().ok();
            if e.file_name()
                .to_string_lossy()
                .starts_with("airlock-test-vault-")
                && e.metadata().ok().and_then(old) > Some(Duration::from_secs(3600))
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        VaultConfig {
            dir: tempfile::Builder::new()
                .prefix("airlock-test-vault-")
                .tempdir()
                .unwrap()
                .keep(),
            keys: Arc::new(MemoryKeys::default()),
        }
    });
    VAULT.clone()
}

/// Signs in the way the user does: an interactive browser opens `url`, whose page
/// sets whatever the site's login would and then says "signed in".
pub async fn sign_in(alias: &str, url: &str, sites: &[&str]) {
    sign_in_window(alias, url, sites).await.shutdown().await;
}

/// The same, but leaves the window open.
pub async fn sign_in_window(alias: &str, url: &str, sites: &[&str]) -> Arc<Engine> {
    let engine = Engine::new(EngineConfig {
        interactive: true,
        warm_sessions: 0,
        block_trackers: false,
        ..test_config()
    });
    let vault = engine.vault().await.unwrap();
    if vault.account(alias).is_err() {
        vault
            .add(alias, url, sites.iter().map(|s| s.to_string()).collect())
            .unwrap();
    }
    let s = engine
        .open_session(OpenOptions {
            account: Some(alias.into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let go = Step {
        action: "navigate".into(),
        url: Some(url.into()),
        ..Default::default()
    };
    let ready = Step {
        action: "wait".into(),
        text: Some("signed in".into()),
        ..Default::default()
    };
    let r = s.act(&[go, ready], None).await.unwrap();
    assert!(r.error.is_none(), "{}", r.text);
    engine
}

pub fn test_config() -> EngineConfig {
    EngineConfig {
        vault: test_vault(),
        private_hosts: [
            "app.localhost",
            "a.app.localhost",
            "other.localhost",
            "third.localhost",
        ]
        .map(String::from)
        .to_vec(),
        downloads_dir: std::env::temp_dir().join("airlock-test-downloads"),
        warm_sessions: 2,
        ..Default::default()
    }
}

pub async fn tools() -> Arc<Toolbox> {
    static TOOLS: OnceCell<Arc<Toolbox>> = OnceCell::const_new();
    TOOLS
        .get_or_init(|| async {
            let _ = tracing_subscriber::fmt()
                .with_test_writer()
                .with_env_filter(std::env::var("AIRLOCK_LOG").unwrap_or("warn".into()))
                .try_init();
            Arc::new(Toolbox::new(Engine::new(test_config())))
        })
        .await
        .clone()
}

/// An open session with shorthands for the calls tests make most.
pub struct Agent {
    pub tools: Arc<Toolbox>,
    pub session: String,
    pub last: String,
}

impl Agent {
    pub async fn open(url: &str) -> Self {
        Self::open_with(json!({ "url": url })).await
    }

    pub async fn open_with(args: Value) -> Self {
        Self::open_in(tools().await, args).await
    }

    pub async fn open_in(tools: Arc<Toolbox>, args: Value) -> Self {
        let out = tools.call("open_session", args).await.unwrap();
        let text = out.as_text();
        let session = text
            .lines()
            .find_map(|l| l.strip_prefix("session: "))
            .unwrap_or_else(|| panic!("no session: {text}"))
            .to_string();
        Self {
            tools,
            session,
            last: text,
        }
    }

    pub async fn try_act(&mut self, steps: Value) -> ToolOutput {
        self.try_with(json!({ "steps": steps })).await
    }

    pub async fn try_act_in(&mut self, tab: &str, steps: Value) -> ToolOutput {
        self.try_with(json!({ "tab": tab, "steps": steps })).await
    }

    async fn try_with(&mut self, mut args: Value) -> ToolOutput {
        args["session"] = self.session.clone().into();
        let r = self.tools.call("act", args).await.unwrap();
        self.last = r.as_text();
        r
    }

    pub async fn act(&mut self, steps: Value) -> String {
        let r = self.try_act(steps).await;
        assert!(!r.is_error, "act failed: {}", self.last);
        self.last.clone()
    }

    pub async fn act_in(&mut self, tab: &str, steps: Value) -> String {
        let r = self.try_act_in(tab, steps).await;
        assert!(!r.is_error, "act failed: {}", self.last);
        self.last.clone()
    }

    pub async fn observe(&mut self, mut args: Value) -> String {
        args["session"] = self.session.clone().into();
        let r = self.tools.call("observe", args).await.unwrap();
        assert!(!r.is_error, "observe failed: {}", r.as_text());
        self.last = r.as_text();
        self.last.clone()
    }

    pub async fn page(&mut self) -> String {
        self.observe(json!({})).await
    }

    /// Ref of the first element whose token contains `what`, e.g. `button "Save"`.
    pub fn find(&self, what: &str) -> String {
        find_ref(&self.last, what).unwrap_or_else(|| panic!("no {what:?} in:\n{}", self.last))
    }

    pub async fn close(self) {
        self.tools
            .call("close_session", json!({ "session": self.session }))
            .await;
    }
}

pub fn find_ref(text: &str, what: &str) -> Option<String> {
    let at = text.find(what)?;
    let open = text[..at].rfind('[')?;
    Some(text[open + 1..].split(' ').next()?.to_string())
}
