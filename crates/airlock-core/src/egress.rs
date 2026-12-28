//! Per-session egress guard.
//!
//! Every browser context gets its own loopback proxy port, and that proxy is the
//! only way out for the context: pages, workers, WebSockets, beacons and prefetches
//! alike. TLS is tunnelled untouched. The guard decides per host, resolves DNS
//! itself and connects to the address it validated, so a name cannot pass the
//! check and then rebind to an internal address.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::AbortHandle;
use tokio::time::timeout;

use crate::blocklist;

#[derive(Debug, Clone, Default)]
pub struct EgressPolicy {
    pub block_trackers: bool,
    /// Hosts allowed to resolve to loopback or private addresses. Everything else
    /// is refused, so pages cannot reach routers, NAS boxes or cloud metadata.
    pub private_hosts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    Tracker,
    PrivateNetwork,
    Port,
}

impl Denial {
    pub fn reason(self) -> &'static str {
        match self {
            Denial::Tracker => "tracker",
            Denial::PrivateNetwork => "private network address",
            Denial::Port => "port not allowed",
        }
    }
}

pub struct Egress {
    policy: EgressPolicy,
    denied: Mutex<VecDeque<(String, Denial)>>,
    port: u16,
    accept_task: AbortHandle,
}

const MAX_HEAD: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);

impl Egress {
    pub async fn start(policy: EgressPolicy) -> io::Result<Arc<Self>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        Ok(Arc::new_cyclic(|weak: &std::sync::Weak<Self>| {
            let weak = weak.clone();
            let task = tokio::spawn(async move {
                loop {
                    let Ok((sock, _)) = listener.accept().await else {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    };
                    let Some(this) = weak.upgrade() else { return };
                    tokio::spawn(async move {
                        let _ = sock.set_nodelay(true);
                        if let Err(e) = this.serve(sock).await {
                            tracing::trace!("egress connection: {e}");
                        }
                    });
                }
            });
            Self {
                policy,
                denied: Mutex::new(VecDeque::new()),
                port,
                accept_task: task.abort_handle(),
            }
        }))
    }

    pub fn proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The reason `host` was last refused, if it was.
    pub fn denial_for(&self, host: &str) -> Option<Denial> {
        let host = normalize_host(host);
        self.denied
            .lock()
            .iter()
            .rev()
            .find(|(h, _)| *h == host)
            .map(|(_, d)| *d)
    }

    fn deny(&self, host: &str, why: Denial) {
        if why != Denial::Tracker {
            tracing::debug!("egress refused {host}: {}", why.reason());
        }
        let mut q = self.denied.lock();
        if q.iter().any(|(h, d)| h == host && *d == why) {
            return;
        }
        if q.len() >= 64 {
            q.pop_front();
        }
        q.push_back((host.to_string(), why));
    }

    /// Host-level decision, before any DNS lookup.
    fn check(&self, host: &str, port: u16) -> Result<bool, Denial> {
        let p = &self.policy;
        let private_ok = p.private_hosts.iter().any(|h| h == host);
        if p.block_trackers && blocklist::is_tracker(host) {
            return Err(Denial::Tracker);
        }
        if !private_ok && !matches!(port, 80 | 443 | 1024..) {
            return Err(Denial::Port);
        }
        Ok(private_ok)
    }

    async fn connect(&self, host: &str, port: u16) -> Result<TcpStream, Refusal> {
        let host = normalize_host(host);
        let private_ok = self.check(&host, port).map_err(|d| {
            self.deny(&host, d);
            Refusal::Denied
        })?;

        let addrs: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![SocketAddr::new(ip, port)]
        } else if host == "localhost" || host.ends_with(".localhost") {
            // RFC 6761: always loopback, never asked of a resolver.
            vec![SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port)]
        } else {
            timeout(
                CONNECT_TIMEOUT,
                tokio::net::lookup_host((host.as_str(), port)),
            )
            .await
            .map_err(|_| Refusal::Unreachable)?
            .map_err(|_| Refusal::Unreachable)?
            .collect()
        };
        let usable: Vec<SocketAddr> = addrs
            .iter()
            .copied()
            .filter(|a| private_ok || is_public(a.ip()))
            .collect();
        if usable.is_empty() {
            if addrs.is_empty() {
                return Err(Refusal::Unreachable);
            }
            self.deny(&host, Denial::PrivateNetwork);
            return Err(Refusal::Denied);
        }
        dial(&usable).await.ok_or(Refusal::Unreachable)
    }

    async fn serve(&self, mut client: TcpStream) -> io::Result<()> {
        let mut buf = Vec::with_capacity(4096);
        let head_len = loop {
            let n = timeout(HEAD_TIMEOUT, client.read_buf(&mut buf))
                .await
                .map_err(|_| io::ErrorKind::TimedOut)??;
            if n == 0 {
                return Ok(());
            }
            if let Some(i) = find_head_end(&buf) {
                break i;
            }
            if buf.len() > MAX_HEAD {
                return respond(&mut client, "431 Request Header Fields Too Large").await;
            }
        };
        let Some(req) = Head::parse(&buf[..head_len]) else {
            return respond(&mut client, "400 Bad Request").await;
        };
        let rest = &buf[head_len..];

        match req.kind {
            Kind::Connect { host, port } => {
                let mut upstream = match self.connect(&host, port).await {
                    Ok(s) => s,
                    Err(r) => return respond(&mut client, r.status()).await,
                };
                client
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await?;
                if !rest.is_empty() {
                    upstream.write_all(rest).await?;
                }
                tokio::io::copy_bidirectional_with_sizes(
                    &mut client,
                    &mut upstream,
                    64 * 1024,
                    64 * 1024,
                )
                .await?;
                Ok(())
            }
            Kind::Plain {
                host,
                port,
                head,
                body_len,
            } => {
                let mut upstream = match self.connect(&host, port).await {
                    Ok(s) => s,
                    // An HTTP answer would look like the site's own; hang up so
                    // the request fails instead.
                    Err(Refusal::Denied) => return Ok(()),
                    Err(r) => return respond(&mut client, r.status()).await,
                };
                upstream.write_all(&head).await?;
                // Exactly one request per connection. Forwarding anything past the
                // declared body would let a second request, possibly for another
                // host, ride on a connection that was only approved for this one.
                let now = rest.len().min(body_len as usize);
                upstream.write_all(&rest[..now]).await?;
                let (mut cr, mut cw) = client.split();
                let (mut ur, mut uw) = upstream.split();
                let mut body = (&mut cr).take(body_len - now as u64);
                let up = async {
                    tokio::io::copy(&mut body, &mut uw).await?;
                    // Keep our half open: some servers treat a half-close as abort.
                    std::future::pending::<io::Result<()>>().await
                };
                let down = async {
                    tokio::io::copy(&mut ur, &mut cw).await?;
                    cw.shutdown().await
                };
                tokio::select! { r = up => r, r = down => r }
            }
        }
    }
}

impl Drop for Egress {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

enum Refusal {
    Denied,
    Unreachable,
}

impl Refusal {
    fn status(&self) -> &'static str {
        match self {
            Refusal::Denied => "403 Blocked by Airlock",
            Refusal::Unreachable => "502 Bad Gateway",
        }
    }
}

async fn respond(client: &mut TcpStream, status: &str) -> io::Result<()> {
    let msg = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(msg.as_bytes()).await?;
    client.shutdown().await
}

/// Happy-eyeballs-lite: start each address 250 ms after the previous one and take
/// whichever connects first.
async fn dial(addrs: &[SocketAddr]) -> Option<TcpStream> {
    let mut set = tokio::task::JoinSet::new();
    for (i, addr) in addrs.iter().copied().take(6).enumerate() {
        set.spawn(async move {
            tokio::time::sleep(Duration::from_millis(250 * i as u64)).await;
            timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
                .await
                .ok()?
                .ok()
        });
    }
    while let Some(r) = set.join_next().await {
        if let Ok(Some(s)) = r {
            let _ = s.set_nodelay(true);
            return Some(s);
        }
    }
    None
}

pub fn normalize_host(h: &str) -> String {
    h.trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

enum Kind {
    Connect {
        host: String,
        port: u16,
    },
    Plain {
        host: String,
        port: u16,
        head: Vec<u8>,
        body_len: u64,
    },
}

struct Head {
    kind: Kind,
}

impl Head {
    fn parse(raw: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(raw).ok()?;
        let mut lines = text.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        if first.next().is_some() || !version.starts_with("HTTP/1.") {
            return None;
        }
        if method == "CONNECT" {
            let (host, port) = target.rsplit_once(':')?;
            return Some(Self {
                kind: Kind::Connect {
                    host: host.to_string(),
                    port: port.parse().ok()?,
                },
            });
        }
        let url = url::Url::parse(target).ok()?;
        if url.scheme() != "http" {
            return None;
        }
        let host = url.host_str()?.to_string();
        let port = url.port().unwrap_or(80);
        let mut path = url.path().to_string();
        if let Some(q) = url.query() {
            path.push('?');
            path.push_str(q);
        }
        let mut head = format!("{method} {path} {version}\r\n");
        let mut body_len = None;
        for line in lines.take_while(|l| !l.is_empty()) {
            let (name, value) = line.split_once(':')?;
            match name.to_ascii_lowercase().as_str() {
                "proxy-connection" | "connection" | "proxy-authorization" | "keep-alive" => {}
                // Ambiguous framing is how requests get smuggled; refuse it.
                "transfer-encoding" => return None,
                "content-length" => {
                    let n: u64 = value.trim().parse().ok()?;
                    if body_len.replace(n).is_some_and(|old| old != n) {
                        return None;
                    }
                    head.push_str(&format!("Content-Length: {n}\r\n"));
                }
                _ => {
                    head.push_str(line);
                    head.push_str("\r\n");
                }
            }
        }
        head.push_str("Connection: close\r\n\r\n");
        Some(Self {
            kind: Kind::Plain {
                host,
                port,
                head: head.into_bytes(),
                body_len: body_len.unwrap_or(0),
            },
        })
    }
}

/// Whether an address is globally routable unicast.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b)) // CGNAT, Tailscale
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19)))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    // Transition prefixes embed an IPv4 address that must be checked itself.
    if s[0] == 0x64 && s[1] == 0xff9b {
        let [.., g, h] = s;
        return s[2] == 0
            && is_public_v4(Ipv4Addr::new(
                (g >> 8) as u8,
                g as u8,
                (h >> 8) as u8,
                h as u8,
            ));
    }
    if s[0] == 0x2002 {
        return is_public_v4(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        ));
    }
    // Only 2000::/3 is global unicast; minus Teredo and documentation ranges.
    (s[0] & 0xe000) == 0x2000
        && !(s[0] == 0x2001 && s[1] < 0x200)
        && !(s[0] == 0x2001 && s[1] == 0xdb8)
        && !(s[0] == 0x3fff && s[1] < 0x1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_ranges_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.100.1.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001:0:1::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "142.250.1.1",
            "2606:4700::1111",
            "64:ff9b::808:808",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn plain_requests_are_rewritten_to_origin_form() {
        let h = Head::parse(
            b"POST http://ex.com:81/a?b=1 HTTP/1.1\r\nHost: ex.com:81\r\nProxy-Connection: keep-alive\r\nContent-Length: 3\r\n\r\n",
        )
        .unwrap();
        let Kind::Plain {
            host,
            port,
            head,
            body_len,
        } = h.kind
        else {
            panic!()
        };
        assert_eq!((host.as_str(), port, body_len), ("ex.com", 81, 3));
        let head = String::from_utf8(head).unwrap();
        assert!(head.starts_with("POST /a?b=1 HTTP/1.1\r\n"));
        assert!(head.contains("Connection: close"));
        assert!(!head.to_lowercase().contains("proxy-connection"));
    }

    #[test]
    fn ambiguous_framing_is_rejected() {
        assert!(
            Head::parse(b"POST http://e.com/ HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n")
                .is_none()
        );
        assert!(
            Head::parse(
                b"POST http://e.com/ HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n"
            )
            .is_none()
        );
        assert!(Head::parse(b"GET file:///etc/passwd HTTP/1.1\r\n\r\n").is_none());
    }

    async fn ask(port: u16, req: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out).await;
        out
    }

    #[tokio::test]
    async fn refuses_private_and_tracker_hosts() {
        let e = Egress::start(EgressPolicy {
            block_trackers: true,
            private_hosts: vec![],
        })
        .await
        .unwrap();
        let r = ask(e.port, "CONNECT 127.0.0.1:443 HTTP/1.1\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert_eq!(e.denial_for("127.0.0.1"), Some(Denial::PrivateNetwork));
        let r = ask(
            e.port,
            "CONNECT www.google-analytics.com:443 HTTP/1.1\r\n\r\n",
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        let r = ask(e.port, "CONNECT example.com:25 HTTP/1.1\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
    }

    #[tokio::test]
    async fn second_request_on_a_plain_connection_is_not_forwarded() {
        let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = up.local_addr().unwrap().port();
        let seen = tokio::spawn(async move {
            let (mut s, _) = up.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let mut got = Vec::new();
            while let Ok(Ok(n)) = timeout(Duration::from_millis(300), s.read(&mut buf)).await {
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            String::from_utf8(got).unwrap()
        });
        let e = Egress::start(EgressPolicy {
            block_trackers: false,
            private_hosts: vec!["127.0.0.1".into()],
        })
        .await
        .unwrap();
        let req = format!(
            "GET http://127.0.0.1:{port}/one HTTP/1.1\r\nHost: x\r\n\r\nGET http://evil/two HTTP/1.1\r\nHost: evil\r\n\r\n"
        );
        ask(e.port, &req).await;
        let got = seen.await.unwrap();
        assert!(got.starts_with("GET /one"));
        assert!(!got.contains("two"), "{got}");
    }
}
