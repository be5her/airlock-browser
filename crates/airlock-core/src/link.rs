//! How agents reach an engine that runs in another process, normally the desktop app.
//!
//! The channel carries MCP and nothing else: whoever holds it can use the tools, but
//! cannot answer approvals, read the vault or change settings. Its address is random
//! and stands, with a token, in a file only the user can read.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, split,
};
use tokio::task::JoinSet;

use crate::engine::Engine;
use crate::mcp;
use crate::tools::Toolbox;

const HELLO: Duration = Duration::from_secs(5);
/// Sent when the client has nothing more to say. Named pipes cannot be half closed.
pub const END: &str = "{\"jsonrpc\":\"2.0\",\"method\":\"airlock/end\"}\n";

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

#[derive(Serialize, Deserialize)]
struct Address {
    name: String,
    token: String,
    pid: u32,
}

fn address_file(dir: &Path) -> PathBuf {
    dir.join("app.json")
}

fn random() -> String {
    format!("{:032x}", rand::random::<u128>())
}

#[cfg(windows)]
mod os {
    use super::*;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    pub struct Listener {
        name: String,
        next: NamedPipeServer,
    }

    fn server(name: &str, first: bool) -> io::Result<NamedPipeServer> {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create(name)
    }

    pub fn new_name(_dir: &Path) -> String {
        format!(r"\\.\pipe\airlock-{}", random())
    }

    impl Listener {
        pub fn bind(name: &str) -> io::Result<Self> {
            Ok(Self {
                next: server(name, true)?,
                name: name.into(),
            })
        }

        pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
            self.next.connect().await?;
            let next = server(&self.name, false)?;
            Ok(std::mem::replace(&mut self.next, next))
        }
    }

    pub async fn connect(name: &str) -> io::Result<impl Stream + use<>> {
        const BUSY: i32 = 231;
        for _ in 0..50 {
            match ClientOptions::new().open(name) {
                Err(e) if e.raw_os_error() == Some(BUSY) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                r => return r,
            }
        }
        ClientOptions::new().open(name)
    }
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::{UnixListener, UnixStream};

    pub struct Listener(UnixListener, PathBuf);

    pub fn new_name(dir: &Path) -> String {
        dir.join(format!("app-{}.sock", &random()[..8]))
            .display()
            .to_string()
    }

    impl Listener {
        pub fn bind(name: &str) -> io::Result<Self> {
            let l = UnixListener::bind(name)?;
            std::fs::set_permissions(name, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self(l, name.into()))
        }

        pub async fn accept(&mut self) -> io::Result<UnixStream> {
            self.0.accept().await.map(|(s, _)| s)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.1);
        }
    }

    pub async fn connect(name: &str) -> io::Result<impl Stream + use<>> {
        UnixStream::connect(name).await
    }
}

/// Serves agents until dropped.
pub struct Host {
    file: PathBuf,
    token: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.task.abort();
        // Unless a newer host has taken over.
        if read_address(&self.file).is_some_and(|a| a.token == self.token) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

fn read_address(file: &Path) -> Option<Address> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Lets agents that find `dir` use `engine`. Needs a runtime.
pub fn host(engine: Arc<Engine>, dir: &Path) -> io::Result<Host> {
    std::fs::create_dir_all(dir)?;
    let name = os::new_name(dir);
    let mut listener = os::Listener::bind(&name)?;
    let token = random();
    let file = address_file(dir);
    let address = Address {
        name,
        token: token.clone(),
        pid: std::process::id(),
    };
    // Private from the start: temporary files are created for the user alone.
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    io::Write::write_all(&mut tmp, &serde_json::to_vec(&address)?)?;
    tmp.persist(&file).map_err(|e| e.error)?;
    let expected = token.clone();
    let task = tokio::spawn(async move {
        let mut clients = JoinSet::new();
        loop {
            while clients.try_join_next().is_some() {}
            match listener.accept().await {
                Ok(s) => {
                    clients.spawn(client(engine.clone(), s, expected.clone()));
                }
                Err(e) => {
                    tracing::warn!("an agent could not connect: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    });
    Ok(Host { file, token, task })
}

async fn client(engine: Arc<Engine>, stream: impl Stream + 'static, token: String) {
    let (r, mut w) = split(stream);
    let mut r = BufReader::new(r);
    let mut line = Vec::new();
    let hello = async {
        let mut first = (&mut r).take(200);
        first.read_until(b'\n', &mut line).await
    };
    let read = tokio::time::timeout(HELLO, hello).await;
    let given = line.strip_suffix(b"\n").unwrap_or_default();
    if !matches!(read, Ok(Ok(_))) || !same(given, token.as_bytes()) {
        return;
    }
    if w.write_all(b"ok\n").await.is_err() {
        return;
    }
    let tools = Arc::new(Toolbox::new(engine));
    // Also when this task is dropped, so that no account stays open.
    struct Leave(Arc<Toolbox>);
    impl Drop for Leave {
        fn drop(&mut self) {
            let tools = self.0.clone();
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move { tools.close_all().await });
            }
        }
    }
    let _leave = Leave(tools.clone());
    let _ = mcp::serve(tools, r, w).await;
}

/// Takes as long for a near miss as for a far one.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// Connects to the engine that serves `dir`, if one is running.
pub async fn connect(dir: &Path) -> Option<impl Stream + use<>> {
    let a = read_address(&address_file(dir))?;
    let joined = async {
        let mut s = os::connect(&a.name).await.ok()?;
        s.write_all(format!("{}\n", a.token).as_bytes())
            .await
            .ok()?;
        let mut ok = [0; 3];
        s.read_exact(&mut ok).await.ok()?;
        (&ok == b"ok\n").then_some(s)
    };
    tokio::time::timeout(HELLO, joined).await.ok()?
}

/// Passes MCP between a client on `input`/`output` and a connected engine until
/// either side ends. Returns whether it was the client that did.
pub async fn relay(
    stream: impl Stream,
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> bool {
    let (mut r, mut w) = split(stream);
    let mut client_left = false;
    {
        let up = async {
            let _ = tokio::io::copy(&mut input, &mut w).await;
            // In case the last line was cut short.
            let _ = w.write_all(b"\n").await;
            let _ = w.write_all(END.as_bytes()).await;
            let _ = w.flush().await;
        };
        let down = async {
            let mut buf = vec![0; 64 * 1024];
            while let Ok(n @ 1..) = r.read(&mut buf).await {
                if output.write_all(&buf[..n]).await.is_err() || output.flush().await.is_err() {
                    break;
                }
            }
        };
        tokio::pin!(up, down);
        tokio::select! {
            () = &mut down => {}
            () = &mut up => {
                client_left = true;
                down.await;
            }
        }
    }
    client_left
}
