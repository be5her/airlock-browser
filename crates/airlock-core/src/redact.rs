//! Keeps credentials that show up in URLs and JSON out of what the agent reads.

use serde_json::Value;

pub(crate) const HIDDEN: &str = "(hidden)";

/// Whether a parameter or JSON key conventionally holds a credential.
pub(crate) fn is_secret_name(name: &str) -> bool {
    let n: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    const EXACT: &[&str] = &[
        "auth",
        "code",
        "jwt",
        "key",
        "otp",
        "pass",
        "pin",
        "pwd",
        "sid",
        "sig",
        "state",
        "ticket",
        "nonce",
        "assertion",
        "cvv",
        "cvc",
        "ssn",
        "hash",
        "session",
        "bearer",
    ];
    const PART: &[&str] = &[
        "token",
        "secret",
        "passw",
        "passcode",
        "apikey",
        "accesskey",
        "privatekey",
        "signature",
        "sessionid",
        "sessid",
        "sesskey",
        "credential",
        "csrf",
        "xsrf",
        "samlre",
        "authorization",
        "authcode",
        "cookie",
        "cardnumber",
        "refreshkey",
    ];
    EXACT.contains(&n.as_str()) || PART.iter().any(|p| n.contains(p))
}

/// Names of fields that pages renew by themselves while one looks at them.
pub(crate) fn is_one_time(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "csrf",
        "xsrf",
        "nonce",
        "captcha",
        "turnstile",
        "requestverification",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// Whether a value looks like a random credential rather than something typed or
/// displayed: a JWT, or a long run mixing letters and digits.
pub(crate) fn looks_like_token(v: &str) -> bool {
    if v.len() < 20 {
        return false;
    }
    if v.starts_with("eyJ") && v.matches('.').count() >= 2 {
        return true;
    }
    let dense = v
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.~+/=%".contains(&b));
    let digits = v.bytes().filter(u8::is_ascii_digit).count();
    let upper = v.bytes().filter(u8::is_ascii_uppercase).count();
    let lower = v.bytes().filter(u8::is_ascii_lowercase).count();
    let words = v.split(['-', '_', '.', '+', '/']).count();
    dense && v.len() >= 32 && digits >= 4 && (upper >= 4 && lower >= 4 || words <= 2)
        || dense && digits >= 3 && upper >= 3 && lower >= 3 && words <= 3
}

/// Hides credentials in a query string or fragment, keeping ordinary parameters:
/// agents need to see `?q=shoes&page=2`.
pub(crate) fn url(raw: &str) -> String {
    crate::snapshot::clip(&whole_url(raw), 500)
}

/// The same without shortening it, for where secrets have to be found in it first.
pub(crate) fn whole_url(raw: &str) -> String {
    let (rest, fragment) = match raw.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (raw, None),
    };
    let (base, query) = match rest.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (rest, None),
    };
    let mut out: String = base
        .split('/')
        .map(|seg| if looks_like_token(seg) { HIDDEN } else { seg })
        .collect::<Vec<_>>()
        .join("/");
    if let Some(q) = query {
        out.push('?');
        out.push_str(&params(q));
    }
    if let Some(f) = fragment {
        out.push('#');
        if f.contains('=') || looks_like_token(f) {
            out.push_str(&params(f));
        } else {
            out.push_str(f);
        }
    }
    // One line, no spaces: the result is printed among our own markup.
    out.retain(|c| !c.is_whitespace() && !c.is_control());
    out
}

fn params(q: &str) -> String {
    q.split('&')
        .map(|p| match p.split_once('=') {
            Some((k, v)) if !v.is_empty() && (is_secret_name(k) || looks_like_token(v)) => {
                format!("{k}={HIDDEN}")
            }
            None if looks_like_token(p) => HIDDEN.into(),
            _ => p.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Hides credential-bearing fields anywhere in a JSON document.
pub(crate) fn json(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                match v {
                    Value::String(s) if !s.is_empty() && json_secret(k, s) => {
                        *s = HIDDEN.into();
                    }
                    Value::Array(a) if json_secret(k, "") => {
                        for v in a {
                            match v {
                                Value::String(s) if !s.is_empty() => *s = HIDDEN.into(),
                                v => random_values(v),
                            }
                        }
                    }
                    Value::Object(_) if json_secret(k, "") => random_values(v),
                    _ => json(v),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(json),
        Value::String(s) if s.starts_with("eyJ") && looks_like_token(s) => *s = HIDDEN.into(),
        _ => {}
    }
}

/// Under a name like `tokens` there are also labels and dates, which may stay.
fn random_values(v: &mut Value) {
    json(v);
    match v {
        Value::Object(m) => m.values_mut().for_each(random_values),
        Value::Array(a) => a.iter_mut().for_each(random_values),
        Value::String(s) if looks_like_token(s) => *s = HIDDEN.into(),
        _ => {}
    }
}

/// `code`, `key`, `state` and the like are ordinary words in API payloads, so
/// those only count when the value looks random too.
fn json_secret(key: &str, value: &str) -> bool {
    const AMBIGUOUS: &[&str] = &["code", "key", "state", "hash", "pin", "session", "auth"];
    if AMBIGUOUS.contains(&key.to_ascii_lowercase().as_str()) {
        return looks_like_token(value);
    }
    is_secret_name(key) && !matches!(value, "true" | "false")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn urls_lose_credentials_but_keep_meaning() {
        for (raw, want) in [
            (
                "https://a.b/s?q=red+shoes&page=2",
                "https://a.b/s?q=red+shoes&page=2",
            ),
            (
                "https://a.b/cb?code=abc&state=xyz&next=/home",
                "https://a.b/cb?code=(hidden)&state=(hidden)&next=/home",
            ),
            (
                "https://a.b/#access_token=zzz&expires_in=3600",
                "https://a.b/#access_token=(hidden)&expires_in=3600",
            ),
            ("https://a.b/doc#section-2", "https://a.b/doc#section-2"),
            (
                "https://a.b/r/3f9aB2c4D5e6F7a8B9c0D1e2F3a4",
                "https://a.b/r/(hidden)",
            ),
            (
                "https://a.b/news/how-we-moved-12-servers-in-2026",
                "https://a.b/news/how-we-moved-12-servers-in-2026",
            ),
            (
                "https://a.b/?x=eyJhbGciOi.eyJzdWIiOi.c2lnbmF0",
                "https://a.b/?x=(hidden)",
            ),
        ] {
            assert_eq!(url(raw), want);
        }
    }

    #[test]
    fn json_credentials_are_hidden_at_any_depth() {
        let mut v = json!({
            "user": { "name": "Ada", "accessToken": "abc", "id": 7 },
            "items": [{ "code": "SAVE10", "csrf_token": "q" }],
            "next": "eyJhbGciOiJI.eyJzdWIiOiIx.SflKxwRJSMeK",
            "tokens": [{ "name": "CI", "value": "ghs_16C7e42F292c6912E7710c838347Ae178B4a" }],
            "secrets": ["abc", ["ghs_16C7e42F292c6912E7710c838347Ae178B4a"]],
        });
        json(&mut v);
        assert_eq!(
            v,
            json!({
                "user": { "name": "Ada", "accessToken": "(hidden)", "id": 7 },
                "items": [{ "code": "SAVE10", "csrf_token": "(hidden)" }],
                "next": "(hidden)",
                "tokens": [{ "name": "CI", "value": "(hidden)" }],
                "secrets": ["(hidden)", ["(hidden)"]],
            })
        );
    }
}
