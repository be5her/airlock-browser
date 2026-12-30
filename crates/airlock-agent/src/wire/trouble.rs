//! What can go wrong with a provider, in terms the user can do something about.

use std::time::Duration;

use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Endpoint, s};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// The key is wrong, or was deleted.
    KeyRefused,
    /// The key is right, but not for this.
    NotAllowed,
    NoCredit,
    /// Too much was asked for in some time.
    Limit,
    Unreachable,
    /// The provider has a problem of its own.
    Overloaded,
    ModelGone,
    /// The conversation is longer than the model can read.
    TooLong,
    /// The model or its provider does not want to answer this.
    Declined,
    /// Anything else.
    Odd,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trouble {
    pub kind: Kind,
    /// Status of the answer, if there was one.
    pub status: Option<u16>,
    /// What the provider said, without anything that looks like a key.
    pub said: String,
    /// Whether it may work in a moment, without anybody doing anything.
    #[serde(skip)]
    pub passing: bool,
    /// Seconds after which it may work again, if the provider said so.
    pub after: Option<u64>,
}

impl Trouble {
    pub fn new(kind: Kind, said: impl Into<String>) -> Self {
        Self {
            kind,
            status: None,
            said: said.into(),
            passing: false,
            after: None,
        }
    }

    pub fn odd(said: &str) -> Self {
        Self::new(Kind::Odd, said)
    }

    fn passing(kind: Kind, said: &str) -> Self {
        Self {
            passing: true,
            ..Self::new(kind, said)
        }
    }

    /// Whether this is about the provider, and not about one model or one conversation.
    pub fn of_provider(&self) -> bool {
        use Kind::*;
        matches!(
            self.kind,
            KeyRefused | NoCredit | Limit | Unreachable | Overloaded
        )
    }

    pub fn silent() -> Self {
        Self::passing(Kind::Unreachable, "There was no answer.")
    }

    pub fn broke_off() -> Self {
        Self::passing(Kind::Unreachable, "The answer broke off.")
    }

    /// Without the address, which may say more than the user wants to show.
    pub fn network(e: &reqwest::Error) -> Self {
        let said = match () {
            () if e.is_connect() => "No connection could be made.",
            () if e.is_timeout() => "There was no answer in time.",
            () => "The connection broke.",
        };
        Self::passing(Kind::Unreachable, said)
    }
}

/// An error as a provider reports it.
#[derive(Debug, Default)]
pub struct Fault {
    pub status: u16,
    /// Words for programs, of which providers have one to three.
    pub codes: Vec<String>,
    pub message: String,
}

impl Fault {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            status: 0,
            codes: vec![code.into()],
            message: message.into(),
        }
    }

    pub fn read(status: u16, body: &[u8]) -> Self {
        let v: Value = serde_json::from_slice(body).unwrap_or_default();
        // Google's older form is a list of one.
        let v = if v.is_array() { &v[0] } else { &v };
        let mut f = Self::of(&v["error"]);
        f.status = status;
        if f.message.is_empty() {
            f.message = [&v["message"], &v["detail"], &v["error"]]
                .into_iter()
                .find_map(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let text = String::from_utf8_lossy(body);
                    // Pages of proxies say nothing that helps.
                    let page = text.trim_start().starts_with('<') || v.is_object();
                    if page {
                        String::new()
                    } else {
                        text.into_owned()
                    }
                });
        }
        f
    }

    /// The error in an answer that had begun.
    pub fn of(e: &Value) -> Self {
        let mut codes: Vec<String> = [
            &e["type"],
            &e["code"],
            &e["status"],
            &e["details"]["error_code"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .map(str::to_lowercase)
        .collect();
        let details = e["details"].as_array().into_iter().flatten();
        codes.extend(details.filter_map(|d| d["reason"].as_str().map(str::to_lowercase)));
        Self {
            status: 0,
            codes,
            message: s(&e["message"]).into(),
        }
    }

    fn has(&self, words: &[&str]) -> bool {
        self.codes.iter().any(|c| words.contains(&&**c))
    }

    fn kind(&self) -> (Kind, bool) {
        let said = self.message.to_lowercase();
        let says = |words: &[&str]| words.iter().any(|w| said.contains(w));
        if self.has(&[
            "authentication_error",
            "invalid_api_key",
            "authentication",
            "api_key_invalid",
            "unauthenticated",
        ]) || self.status == 401
        {
            return (Kind::KeyRefused, false);
        }
        if self.status == 402
            || self.has(&[
                "billing_error",
                "insufficient_quota",
                "credit_balance_exhausted",
                "payment_required",
            ])
            || says(&["credit balance is too low", "insufficient balance"])
        {
            return (Kind::NoCredit, false);
        }
        // Set by the user or their organisation. Waiting for a minute does not help.
        if self
            .codes
            .iter()
            .any(|c| c.contains("spend_limit") || c.contains("usage_limit"))
            || self.has(&["quota_exceeded"])
        {
            return (Kind::Limit, false);
        }
        if self.status == 429
            || self.has(&[
                "rate_limit_error",
                "rate_limit_exceeded",
                "too_many_requests",
                "slow_down",
                "resource_exhausted",
            ])
        {
            return (Kind::Limit, true);
        }
        if self.status == 413
            || self.has(&[
                "context_length_exceeded",
                "request_too_large",
                "string_above_max_length",
                "exceed_context_size_error",
            ])
            || says(&[
                "prompt is too long",
                "maximum context length",
                "context window",
                "input token count",
            ])
        {
            return (Kind::TooLong, false);
        }
        if self.has(&[
            "model_not_found",
            "not_found_error",
            "not_found",
            "model_decommissioned",
        ]) || self.status == 404
        {
            return (Kind::ModelGone, false);
        }
        if self.status == 403 || self.has(&["permission_error", "permission_denied"]) {
            return (Kind::NotAllowed, false);
        }
        if self.has(&[
            "refusal",
            "content_filter",
            "content_policy_violation",
            "safety",
            "recitation",
            "language",
            "prohibited_content",
            "spii",
            "blocklist",
            "content_blocked",
        ]) {
            return (Kind::Declined, false);
        }
        let own = matches!(self.status, 408 | 409 | 425 | 500..=599)
            || self.has(&[
                "api_error",
                "overloaded_error",
                "server_error",
                "server_is_overloaded",
                "timeout_error",
                "service_unavailable",
                "gateway_timeout",
                "deadline_exceeded",
                "internal",
                "unavailable",
                "aborted",
                // The model has written something its provider could not read.
                "schema_enforcement_failed",
                "malformed_function_call",
                "malformed_tool_call",
                "unexpected_tool_call",
                "too_many_tool_calls",
                "missing_thought_signature",
            ]);
        if own && self.status != 501 {
            return (Kind::Overloaded, true);
        }
        (Kind::Odd, false)
    }

    pub fn explain(&self, e: &Endpoint, headers: Option<&HeaderMap>) -> Trouble {
        let (kind, mut passing) = self.kind();
        let text = |k: &str| headers.and_then(|h| h.get(k)?.to_str().ok());
        if text("x-should-retry") == Some("false") {
            passing = false;
        }
        let ms = text("retry-after-ms").and_then(|t| t.parse::<f64>().ok());
        let after = ms
            .map(|ms| ms / 1000.0)
            .or_else(|| text("retry-after")?.parse().ok())
            .filter(|s| (0.0..1e9).contains(s))
            .map(|s| Duration::from_secs_f64(s).as_secs_f64().ceil() as u64);
        let mut said = clean(&self.message, e.key.as_ref().map(|k| k.as_str()));
        if said.is_empty() {
            said = match self.codes.first() {
                Some(c) => clean(c, None),
                None if (300..400).contains(&self.status) => {
                    "The address leads somewhere else, which Airlock does not follow.".into()
                }
                None => "It gave no reason.".into(),
            };
        }
        Trouble {
            kind,
            status: Some(self.status).filter(|s| *s != 0),
            said,
            passing,
            after,
        }
    }
}

/// Takes out of a provider's words what is, or looks like, a key or a part of one. Some
/// repeat it when they refuse it.
pub fn clean(text: &str, key: Option<&str>) -> String {
    let mut text = text.to_string();
    if let Some(k) = key.filter(|k| k.len() >= 4) {
        text = text.replace(k, "(key)");
    }
    let is_key = |w: &str| {
        let starts = ["sk-", "sk_", "AIza", "AQ.", "key-", "gsk_", "xai-"];
        let masked = w.contains("**") || w.contains("••") || w.contains("...") && w.len() > 8;
        let long = w.len() >= 24
            && w.bytes().any(|b| b.is_ascii_digit())
            && w.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            && !w.starts_with("req_");
        w.len() >= 6 && starts.iter().any(|s| w.starts_with(s)) || masked || long
    };
    let edge = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | ',' | ';' | ':' | '(' | ')' | '<' | '>' | '='
            )
    };
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars().chain([' ']) {
        if edge(c) {
            // The end of a sentence is not part of its last word.
            let bare = word.trim_end_matches('.');
            if is_key(bare) {
                out.push_str("(key)");
            } else {
                out.push_str(&word);
            }
            word.clear();
            out.push(if c.is_control() { ' ' } else { c });
        } else if !c.is_control() {
            word.push(c);
        }
    }
    let out = out.trim();
    match out.char_indices().nth(400) {
        Some((i, _)) => format!("{}…", &out[..i]),
        None => out.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airlock_core::vault::providers::Wire;
    use serde_json::json;

    fn kind(status: u16, body: Value) -> (Kind, bool) {
        let f = Fault::read(status, body.to_string().as_bytes());
        f.kind()
    }

    #[test]
    fn each_provider_s_words_lead_to_the_right_advice() {
        let a = |t: &str, m: &str| json!({ "type": "error", "error": { "type": t, "message": m } });
        assert_eq!(
            kind(401, a("authentication_error", "x")),
            (Kind::KeyRefused, false)
        );
        assert_eq!(kind(402, a("billing_error", "x")), (Kind::NoCredit, false));
        assert_eq!(
            kind(
                400,
                a("invalid_request_error", "Your credit balance is too low")
            ),
            (Kind::NoCredit, false)
        );
        assert_eq!(kind(429, a("rate_limit_error", "x")), (Kind::Limit, true));
        let spent = json!({ "error": { "type": "rate_limit_error", "message": "x", "details": { "error_code": "enforced_spend_limit_reached" } } });
        assert_eq!(kind(429, spent), (Kind::Limit, false));
        assert_eq!(
            kind(529, a("overloaded_error", "x")),
            (Kind::Overloaded, true)
        );
        assert_eq!(
            kind(404, a("not_found_error", "model: x")),
            (Kind::ModelGone, false)
        );
        assert_eq!(
            kind(400, a("invalid_request_error", "prompt is too long: 2 > 1")),
            (Kind::TooLong, false)
        );
        assert_eq!(
            kind(400, a("invalid_request_error", "x")),
            (Kind::Odd, false)
        );

        let o = |t: &str, c: &str| json!({ "error": { "type": t, "code": c, "message": "x" } });
        assert_eq!(
            kind(401, o("invalid_request_error", "invalid_api_key")),
            (Kind::KeyRefused, false)
        );
        assert_eq!(
            kind(429, o("insufficient_quota", "credit_balance_exhausted")),
            (Kind::NoCredit, false)
        );
        assert_eq!(
            kind(
                429,
                o("insufficient_quota_x", "project_spend_limit_exceeded")
            ),
            (Kind::Limit, false)
        );
        assert_eq!(
            kind(503, o("server_error", "server_is_overloaded")),
            (Kind::Overloaded, true)
        );
        assert_eq!(
            kind(400, o("invalid_request_error", "context_length_exceeded")),
            (Kind::TooLong, false)
        );

        let g = |c: &str| json!({ "error": { "code": c, "message": "x" } });
        assert_eq!(kind(401, g("authentication")), (Kind::KeyRefused, false));
        assert_eq!(kind(402, g("payment_required")), (Kind::NoCredit, false));
        assert_eq!(kind(429, g("quota_exceeded")), (Kind::Limit, false));
        assert_eq!(kind(0, g("safety")), (Kind::Declined, false));
        let old = json!([{ "error": { "code": 400, "status": "INVALID_ARGUMENT", "message": "x", "details": [{ "reason": "API_KEY_INVALID" }] } }]);
        assert_eq!(kind(400, old), (Kind::KeyRefused, false));
        assert_eq!(kind(502, json!("<html>")), (Kind::Overloaded, true));
    }

    #[test]
    fn a_key_is_never_repeated() {
        let e = Endpoint {
            wire: Wire::Chat,
            url: "https://x".into(),
            key: Some("local-secret".to_string().into()),
        };
        for said in [
            "Incorrect API key provided: sk-proj-abc***xyz9. You can find it at https://platform.example/keys.",
            "bad key local-secret",
            "token=\"AIzaSyA1234\" refused",
            "Kq2eZvKYlo2C9fW3Kq2eZvKYlo2C9fW3 is unknown",
        ] {
            let body = json!({ "error": { "message": said } }).to_string();
            let t = Fault::read(401, body.as_bytes()).explain(&e, None);
            assert!(t.said.contains("(key)"), "{}", t.said);
            for part in ["abc", "xyz9", "local-secret", "1234", "Kq2e"] {
                assert!(!t.said.contains(part), "{}", t.said);
            }
        }
        assert_eq!(
            clean("Plain words, 12 of them.\nMore", None),
            "Plain words, 12 of them. More"
        );
        assert_eq!(
            Fault::read(502, b"<html>Bad").explain(&e, None).said,
            "It gave no reason."
        );
    }

    #[test]
    fn waiting_times_are_understood() {
        let e = Endpoint {
            wire: Wire::Chat,
            url: String::new(),
            key: None,
        };
        let with = |k: &'static str, v: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(k, v.parse().unwrap());
            Fault::read(429, b"{}").explain(&e, Some(&h))
        };
        assert_eq!(with("retry-after", "20").after, Some(20));
        assert_eq!(with("retry-after-ms", "1500").after, Some(2));
        assert_eq!(with("retry-after", "Wed, 21 Oct").after, None);
        assert!(!with("x-should-retry", "false").passing && with("retry-after", "1").passing);
    }
}
