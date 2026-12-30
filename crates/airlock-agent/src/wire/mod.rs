//! Talking to the models of AI providers, whichever protocol they speak.
//!
//! A conversation is kept in neutral parts, beside what the model itself has written in
//! the form its provider wants back. That goes back unchanged, since signatures in it are
//! checked. A model of another provider gets the neutral parts instead.

mod anthropic;
mod chat;
mod interactions;
mod responses;
mod sse;
mod trouble;

use std::sync::Arc;
use std::time::Duration;

use airlock_core::vault::providers::{Model, Wire};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use trouble::Fault;
pub use trouble::{Kind, Trouble};

/// How long a provider may say nothing at all in the middle of an answer. Some think for
/// minutes without a word.
const SILENCE: Duration = Duration::from_secs(300);
const CONNECT: Duration = Duration::from_secs(20);
/// What an answer may be at most, in bytes.
const MOST: usize = 64 << 20;

/// Where a provider is, and what lets us in.
#[derive(Clone)]
pub struct Endpoint {
    pub wire: Wire,
    pub url: String,
    pub key: Option<Zeroizing<String>>,
}

impl Endpoint {
    /// Whether this is the company that made the protocol, and not a server that is
    /// compatible with it. Those often know only the older parts.
    fn official(&self) -> bool {
        home(self.wire).is_some_and(|u| u == self.url)
    }
}

/// The address of the company behind a protocol.
pub fn home(wire: Wire) -> Option<&'static str> {
    match wire {
        Wire::Anthropic => Some("https://api.anthropic.com"),
        Wire::Responses => Some("https://api.openai.com/v1"),
        Wire::Interactions => Some("https://generativelanguage.googleapis.com/v1beta"),
        Wire::Chat => None,
    }
}

/// Tidies up an address that was typed, or says what is wrong with it.
pub fn address(wire: Wire, typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        let home = home(wire).map(str::to_string);
        return home.ok_or_else(|| "The address is missing".into());
    }
    let full = match typed.contains("://") {
        true => typed.to_string(),
        false => format!("https://{typed}"),
    };
    let bad = || format!("{typed:?} is not a web address");
    let u = url::Url::parse(&full).map_err(|_| bad())?;
    let host = u.host_str().filter(|h| !h.is_empty()).ok_or_else(bad)?;
    match u.scheme() {
        "https" => {}
        "http" if at_home(&u) => {}
        "http" => {
            return Err(format!(
                "{host} is not in your own network, so its address has to start with https. Everything could be read on its way otherwise."
            ));
        }
        _ => return Err(bad()),
    }
    if !u.username().is_empty() || u.password().is_some() || u.query().is_some() {
        return Err("The address must not contain a name, a password or a key".into());
    }
    let mut path = u.path().trim_end_matches('/').to_string();
    // People copy the address of the documentation, with the last part or without the first.
    for end in [
        "/chat/completions",
        "/responses",
        "/messages",
        "/interactions",
    ] {
        path = path.strip_suffix(end).unwrap_or(&path).to_string();
    }
    let path = match (wire, path.as_str()) {
        (Wire::Anthropic, p) => p.strip_suffix("/v1").unwrap_or(p),
        (Wire::Responses | Wire::Chat, "") => "/v1",
        (Wire::Interactions, "") => "/v1beta",
        (_, p) => p,
    };
    Ok(format!("{}{path}", u.origin().ascii_serialization()))
}

/// Whether an address is on this computer or in a private network.
fn at_home(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.');
            !d.contains('.')
                || [".localhost", ".local", ".lan", ".home.arpa", ".internal"]
                    .iter()
                    .any(|e| d.ends_with(e))
        }
        None => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Image {
    pub mime: String,
    /// Base64.
    pub data: String,
}

/// What a tool gave back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub id: String,
    pub name: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Image>,
    #[serde(default)]
    pub failed: bool,
}

/// What a model is told in one go.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Told {
    pub results: Vec<ToolResult>,
    /// Words of Airlock and of the user, which only these can write here. What a page says
    /// is in the results of tools and nowhere else.
    pub texts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Value,
    /// What the model wrote, if it was not valid. There is nothing to run then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken: Option<String>,
}

impl Call {
    /// From the arguments as the model wrote them. Nothing at all stands for none.
    fn new(id: &str, name: &str, raw: &str) -> Self {
        let raw = if raw.trim().is_empty() { "{}" } else { raw };
        let input = serde_json::from_str(raw).ok().filter(Value::is_object);
        Self {
            id: id.into(),
            name: name.into(),
            broken: input.is_none().then(|| raw.to_string()),
            // The model sees again what it wrote, in a form that is valid.
            input: input.unwrap_or_else(|| json!({ "INVALID_JSON": raw })),
        }
    }
}

/// What a model has answered.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer {
    /// Who wrote it: the id of the provider, and the model.
    pub provider: String,
    pub model: String,
    pub text: String,
    pub calls: Vec<Call>,
    /// The answer in its provider's own form.
    pub raw: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Turn {
    Told(Told),
    Answer(Answer),
}

#[derive(Debug, Clone)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

/// One request for an answer.
pub struct Ask<'a> {
    pub provider: &'a str,
    pub model: &'a Model,
    pub system: &'a str,
    pub tools: &'a [Tool],
    pub turns: &'a [Arc<Turn>],
    /// Names the conversation, so that a provider finds what it has kept of it.
    pub about: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// It has said what it had to say.
    Done,
    /// It waits for its tools.
    Tools,
    /// It was cut off for being too long.
    Length,
}

/// Tokens of one or more answers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Read anew.
    pub input: u64,
    /// Read from what the provider had kept.
    pub cached: u64,
    /// Kept by the provider for the next time.
    pub written: u64,
    pub output: u64,
}

impl Usage {
    pub fn read(&self) -> u64 {
        self.input + self.cached + self.written
    }

    pub fn add(&mut self, o: Usage) {
        self.input += o.input;
        self.cached += o.cached;
        self.written += o.written;
        self.output += o.output;
    }
}

#[derive(Debug)]
pub struct Reply {
    pub answer: Answer,
    pub stop: Stop,
    pub usage: Usage,
}

/// What a protocol makes of the events of one answer.
trait Reader: Send {
    /// Returns true once the answer is complete. Text goes to `say` as it comes.
    fn event(&mut self, data: &Value, say: &mut dyn FnMut(&str)) -> Result<bool, Fault>;
    /// Whether an answer that just ends is a complete one.
    fn may_end(&self) -> bool {
        false
    }
    fn reply(self: Box<Self>) -> Result<Parts, Fault>;
}

struct Parts {
    text: String,
    calls: Vec<Call>,
    raw: Vec<Value>,
    stop: Stop,
    usage: Usage,
}

/// The text of an answer, which may come in several pieces that belong apart.
#[derive(Default)]
struct Words {
    all: String,
    apart: bool,
}

impl Words {
    fn begin(&mut self) {
        self.apart = !self.all.is_empty();
    }

    fn add(&mut self, text: &str, say: &mut dyn FnMut(&str)) {
        if text.is_empty() {
            return;
        }
        if std::mem::take(&mut self.apart) {
            self.all.push_str("\n\n");
            say("\n\n");
        }
        self.all.push_str(text);
        say(text);
    }
}

/// An id that every protocol takes. Those of one provider may look strange to another.
fn plain_id(id: &str) -> String {
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let id: String = id.chars().map(|c| if ok(c) { c } else { '_' }).collect();
    // The end tells them apart.
    id[id.len().saturating_sub(64)..].to_string()
}

/// Goes through a conversation and tells for each part whether the answer before it, or it
/// itself, is given back in its own form.
fn with_own<'a>(
    ask: &'a Ask<'_>,
    own: impl Fn(&Answer) -> bool + 'a,
) -> impl Iterator<Item = (&'a Turn, bool)> + 'a {
    let mut last = false;
    ask.turns.iter().map(move |t| {
        if let Turn::Answer(a) = &**t {
            last = a.provider == ask.provider && !a.raw.is_empty() && own(a);
        }
        (&**t, last)
    })
}

/// Stands in for a picture that a model cannot see.
const NO_PICTURE: &str = "(There is a picture here, but this model cannot see pictures.)";

fn picture<'a>(ask: &Ask<'_>, r: &'a ToolResult) -> Option<&'a Image> {
    r.image.as_ref().filter(|_| ask.model.sees != Some(false))
}

fn words(ask: &Ask<'_>, r: &ToolResult) -> String {
    let lost = r.image.is_some() && picture(ask, r).is_none();
    match (r.text.is_empty(), lost) {
        (true, true) => NO_PICTURE.into(),
        (true, false) => "(nothing)".into(),
        (false, true) => format!("{}\n{NO_PICTURE}", r.text),
        (false, false) => r.text.clone(),
    }
}

pub struct Client {
    http: reqwest::Client,
    silence: Duration,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        // The one the updater uses. Does nothing if there is one already.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .user_agent("airlock")
            .connect_timeout(CONNECT)
            // Or the key and the pages could end up somewhere else.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("a client without unusual settings");
        Self {
            http,
            silence: SILENCE,
        }
    }

    /// The same with less patience, for tests.
    #[doc(hidden)]
    pub fn hasty(silence: Duration) -> Self {
        Self {
            silence,
            ..Self::new()
        }
    }

    fn headers(e: &Endpoint) -> Result<HeaderMap, Trouble> {
        let mut h = HeaderMap::new();
        let mut set = |k: &'static str, v: &str, secret: bool| {
            let bad = || {
                Trouble::new(
                    Kind::KeyRefused,
                    "The key has characters in it that no key has.",
                )
            };
            let mut v = HeaderValue::from_str(v).map_err(|_| bad())?;
            v.set_sensitive(secret);
            h.insert(HeaderName::from_static(k), v);
            Ok::<_, Trouble>(())
        };
        if let Some(key) = &e.key {
            match e.wire {
                Wire::Anthropic => set("x-api-key", key, true)?,
                Wire::Interactions => set("x-goog-api-key", key, true)?,
                Wire::Responses | Wire::Chat => {
                    set(
                        "authorization",
                        &Zeroizing::new(format!("Bearer {}", **key)),
                        true,
                    )?;
                }
            }
        }
        if e.wire == Wire::Anthropic {
            for (k, v) in anthropic::headers(e.official()) {
                set(k, v, false)?;
            }
        }
        Ok(h)
    }

    /// Sends a request and gives back an answer that is not an error.
    async fn send(
        &self,
        e: &Endpoint,
        r: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, Trouble> {
        let sent = tokio::time::timeout(self.silence, r.headers(Self::headers(e)?).send()).await;
        let answer = match sent {
            Err(_) => return Err(Trouble::silent()),
            Ok(Err(err)) => return Err(Trouble::network(&err)),
            Ok(Ok(a)) => a,
        };
        if answer.status().is_success() {
            return Ok(answer);
        }
        Err(self.refused(e, answer).await)
    }

    async fn refused(&self, e: &Endpoint, answer: reqwest::Response) -> Trouble {
        let status = answer.status().as_u16();
        let headers = answer.headers().clone();
        let body = self.body(answer, 256 << 10).await.unwrap_or_default();
        let fault = Fault::read(status, &body);
        fault.explain(e, Some(&headers))
    }

    async fn body(&self, mut a: reqwest::Response, most: usize) -> Result<Vec<u8>, Trouble> {
        let mut all = Vec::new();
        loop {
            match tokio::time::timeout(self.silence, a.chunk()).await {
                Err(_) => return Err(Trouble::silent()),
                Ok(Err(e)) => return Err(Trouble::network(&e)),
                Ok(Ok(None)) => return Ok(all),
                Ok(Ok(Some(b))) => all.extend_from_slice(&b),
            }
            if all.len() > most {
                return Err(Trouble::odd("The answer is too long."));
            }
        }
    }

    /// The models that a key gives access to, and with it whether the key works. Costs
    /// nothing.
    pub async fn models(&self, e: &Endpoint) -> Result<Vec<Model>, Trouble> {
        let mut all = Vec::new();
        let mut after: Option<String> = None;
        // Lists come in pages.
        for _ in 0..20 {
            let (path, page) = match e.wire {
                Wire::Anthropic => ("/v1/models?limit=1000", "&after_id="),
                Wire::Interactions => ("/models?pageSize=1000", "&pageToken="),
                Wire::Responses | Wire::Chat => ("/models", ""),
            };
            let mut url = format!("{}{path}", e.url);
            if let Some(a) = &after {
                url += page;
                url.extend(url::form_urlencoded::byte_serialize(a.as_bytes()));
            }
            let answer = self.send(e, self.http.get(url)).await?;
            let body = self.body(answer, 16 << 20).await?;
            let v: Value = serde_json::from_slice(&body).map_err(|_| {
                Trouble::odd("This does not look like the address of an AI provider.")
            })?;
            let found = match e.wire {
                Wire::Anthropic => anthropic::models(&v),
                Wire::Interactions => interactions::models(&v),
                Wire::Responses | Wire::Chat => responses::models(&v, e.official()),
            };
            let Some(found) = found else {
                return Err(Trouble::odd(
                    "This does not look like the address of an AI provider.",
                ));
            };
            all.extend(found);
            after = match e.wire {
                Wire::Anthropic if v["has_more"] == true => v["last_id"].as_str(),
                Wire::Interactions => v["nextPageToken"].as_str(),
                _ => None,
            }
            .filter(|t| !t.is_empty())
            .map(str::to_string);
            if after.is_none() {
                break;
            }
        }
        Ok(all)
    }

    /// Asks a model for its next answer. What it says goes to `say` as it comes, but counts
    /// only once all of it is there: until then nothing may be done because of it.
    pub async fn ask(
        &self,
        e: &Endpoint,
        ask: &Ask<'_>,
        say: &mut (dyn FnMut(&str) + Send),
    ) -> Result<Reply, Trouble> {
        let official = e.official();
        let (path, body, mut reader): (_, _, Box<dyn Reader>) = match e.wire {
            Wire::Anthropic => (
                "/v1/messages",
                anthropic::body(ask, official),
                Box::new(anthropic::Read::new(ask, official)),
            ),
            Wire::Responses => (
                "/responses",
                responses::body(ask, official),
                Box::<responses::Read>::default(),
            ),
            Wire::Interactions => (
                "/interactions?alt=sse",
                interactions::body(ask),
                Box::<interactions::Read>::default(),
            ),
            Wire::Chat => (
                "/chat/completions",
                chat::body(ask),
                Box::<chat::Read>::default(),
            ),
        };
        let r = self.http.post(format!("{}{path}", e.url)).json(&body);
        let r = r.header("accept", "text/event-stream");
        let mut answer = self.send(e, r).await?;
        let mut events = sse::Events::default();
        let mut size = 0;
        'read: loop {
            let chunk = match tokio::time::timeout(self.silence, answer.chunk()).await {
                Err(_) => return Err(Trouble::silent()),
                Ok(Err(err)) => return Err(Trouble::network(&err)),
                Ok(Ok(c)) => c,
            };
            let Some(chunk) = chunk else {
                if reader.may_end() {
                    break;
                }
                // Some servers report an error as if it were an answer.
                let rest = events.rest();
                if serde_json::from_slice::<Value>(&rest).is_ok_and(|v| v["error"].is_object()) {
                    return Err(Fault::read(0, &rest).explain(e, None));
                }
                return Err(Trouble::broke_off());
            };
            size += chunk.len();
            if size > MOST {
                return Err(Trouble::odd("The answer is too long."));
            }
            events.add(&chunk);
            while let Some(data) = events.next() {
                if data.trim() == "[DONE]" {
                    if reader.may_end() {
                        break 'read;
                    }
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&data) else {
                    return Err(Trouble::broke_off());
                };
                match reader.event(&v, say) {
                    Ok(true) => break 'read,
                    Ok(false) => {}
                    Err(f) => return Err(f.explain(e, None)),
                }
            }
        }
        let p = reader.reply().map_err(|f| f.explain(e, None))?;
        let stop = match (p.stop, p.calls.is_empty()) {
            // Not all say so.
            (Stop::Done, false) => Stop::Tools,
            (Stop::Tools, true) => Stop::Done,
            (s, _) => s,
        };
        Ok(Reply {
            answer: Answer {
                provider: ask.provider.into(),
                model: ask.model.id.clone(),
                text: p.text,
                calls: p.calls,
                raw: p.raw,
            },
            stop,
            usage: p.usage,
        })
    }
}

/// A count of tokens.
fn n(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_completed_and_only_go_unprotected_at_home() {
        let ok = |w, a: &str| address(w, a).unwrap();
        assert_eq!(ok(Wire::Anthropic, ""), "https://api.anthropic.com");
        assert_eq!(
            ok(Wire::Chat, "http://10.0.4.20:8080"),
            "http://10.0.4.20:8080/v1"
        );
        assert_eq!(
            ok(Wire::Chat, "ai.example/api/v1/"),
            "https://ai.example/api/v1"
        );
        assert_eq!(
            ok(Wire::Chat, "http://localhost:11434/v1/chat/completions"),
            "http://localhost:11434/v1"
        );
        assert_eq!(
            ok(Wire::Anthropic, "https://ai.example/v1"),
            "https://ai.example"
        );
        assert_eq!(
            ok(Wire::Interactions, "g.example"),
            "https://g.example/v1beta"
        );
        for bad in [
            "http://ai.example",
            "http://8.8.8.8/v1",
            "ftp://x",
            "https://me:pw@ai.example",
            "https://ai.example/?key=1",
            "a b",
        ] {
            assert!(address(Wire::Chat, bad).is_err(), "{bad}");
        }
        assert!(address(Wire::Chat, " ").is_err());
    }

    #[test]
    fn ids_of_others_are_made_plain() {
        assert_eq!(plain_id("functions.act:0"), "functions_act_0");
        assert_eq!(plain_id(&"x".repeat(80)).len(), 64);
        assert_eq!(plain_id("é"), "_");
    }
}
