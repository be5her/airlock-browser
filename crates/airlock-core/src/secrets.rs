//! Recognises an account's credentials in text on its way to the agent.
//!
//! This guards against a page that happens to show a credential: a debug view, a
//! settings page, a link with a token in it. A page that wants to smuggle one out can
//! encode it, but such a page could just as well send it to its own server.
//!
//! Hiding a password also tells whoever wrote it that it is the right one. What the
//! agent has said itself is therefore not hidden from it, or it could try out guesses.

use std::collections::{BTreeMap, BTreeSet};

use aho_corasick::{AhoCorasick, MatchKind};
use serde_json::Value;

use crate::redact::{HIDDEN, is_secret_name, looks_like_token};

/// How much of a credential has to show up before we look closer.
const PREFIX: usize = 16;
/// How much of it has to match when it was cut off without a mark.
const ENOUGH: usize = 32;
/// Around what follows a cut that inject.js made, only for finding secrets in it. They are no
/// characters, and it takes them out of what pages say.
pub(crate) const CUT: [char; 2] = ['\u{fdd0}', '\u{fdd1}'];
/// Most values taken from IndexedDB, which can hold thousands of lookalikes.
const MAX_STORED: usize = 5000;
/// Most values overall. Only a site that floods its storage gets there.
const MAX_KNOWN: usize = 50_000;

#[derive(Default)]
pub(crate) struct Secrets {
    /// Each with whether it comes from a cookie or a storage entry, the usual places.
    known: BTreeMap<String, bool>,
    index: Option<(AhoCorasick, Vec<Vec<String>>)>,
    /// What is being learnt comes from one of the usual places.
    main: bool,
    /// Hidden wherever they appear, whatever they look like. Longest first. Each with
    /// the number of the secret that it is a spelling of.
    exact: Vec<(String, usize)>,
    /// Numbers of those the agent has said by itself.
    said: BTreeSet<usize>,
    /// The end of what the agent has said, as a guess can come in pieces.
    recent: String,
}

impl Secrets {
    /// Adds the credentials found in cookies and storage entries. Earlier ones are
    /// kept: a rotated token often stays valid for a while.
    pub fn learn<'a>(
        &mut self,
        cookies: &[Value],
        entries: impl Iterator<Item = (&'a str, &'a str)>,
        documents: impl Iterator<Item = &'a Value>,
    ) {
        let before = self.known.len();
        self.main = true;
        for c in cookies {
            let name = c["name"].as_str().unwrap_or_default();
            let value = c["value"].as_str().unwrap_or_default();
            self.value(value, c["httpOnly"] == true || names_a_session(name));
        }
        for (k, v) in entries {
            self.value(v, is_secret_name(k));
        }
        self.main = false;
        for d in documents {
            self.json(d, false);
        }
        if self.known.len() != before {
            self.reindex();
        }
    }

    /// Hides something the user stored, such as a password.
    pub fn hide(&mut self, v: &str) {
        if self.exact.iter().any(|(e, _)| e == v) {
            return;
        }
        let number = self.exact.iter().map(|(_, n)| n + 1).max().unwrap_or(0);
        let encoded: String = url::form_urlencoded::byte_serialize(v.as_bytes()).collect();
        let quoted = Value::from(v).to_string();
        let html = v
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('"', "&quot;");
        // The way it stands in an address: as one name of the path, or as a page has put it bare
        // behind a `/`, `?` or `#`. Each part of an address is written in its own way.
        let mut spellings: Vec<String> = Vec::new();
        if let Ok(mut u) = url::Url::parse("http://x/") {
            u.set_path(v);
            spellings.push(u.path()[1..].into());
        }
        for before in ["http://x/", "http://x/?", "http://x/#"] {
            if let Ok(u) = url::Url::parse(&format!("{before}{v}")) {
                spellings.extend(u.as_str().strip_prefix(before).map(str::to_string));
            }
        }
        // inject.js also does this to a path, where they would look like a ref.
        let shown = spellings.iter().map(|s| {
            let (path, rest) = s.split_at(s.find(['?', '#']).unwrap_or(s.len()));
            path.replace('[', "%5B").replace(']', "%5D") + rest
        });
        let shown: Vec<_> = shown.collect();
        spellings.extend(shown);
        // Some are taken for more than a name, like `../home`. A path has `/` for a `\`.
        let slashes = |s: &str| s.replace('\\', "/");
        spellings.retain(|s| slashes(&percent_decode(s)) == slashes(v));
        let others = [
            v,
            &encoded,
            &encoded.replace('+', "%20"),
            &quoted[1..quoted.len() - 1],
            &html,
        ];
        for s in others
            .into_iter()
            .chain(spellings.iter().map(String::as_str))
        {
            // Shorter ones would blank out half a page.
            if s.len() >= 4 && !self.exact.iter().any(|(e, _)| e == s) {
                self.exact.push((s.to_string(), number));
            }
        }
        self.exact.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
    }

    /// Whether a text contains something the user stored.
    pub fn gives_away(&self, text: &str) -> bool {
        self.exact.iter().any(|(e, _)| text.contains(e.as_str()))
    }

    /// Takes note of what the agent enters somewhere. Returns whether it had something
    /// in it that the user stored, for the first time.
    pub fn heard(&mut self, text: &str) -> bool {
        if self.exact.is_empty() {
            return false;
        }
        self.recent.push_str(text);
        let decoded = percent_decode(text);
        let mut new = false;
        for (e, n) in &self.exact {
            if !self.said.contains(n) && (self.recent.contains(e) || decoded.contains(e)) {
                self.said.insert(*n);
                new = true;
            }
        }
        let mut cut = self.recent.len().saturating_sub(400);
        while !self.recent.is_char_boundary(cut) {
            cut += 1;
        }
        self.recent.drain(..cut);
        new
    }

    fn value(&mut self, v: &str, sensitive: bool) {
        let decoded = percent_decode(v);
        self.text(v, sensitive);
        if decoded != v {
            self.text(&decoded, sensitive);
        }
    }

    fn text(&mut self, v: &str, sensitive: bool) {
        if v.starts_with(['{', '[', '"'])
            && let Ok(j) = serde_json::from_str::<Value>(v)
        {
            return self.json(&j, sensitive);
        }
        // `s:<id>.<sig>`, `Bearer <t>`, `user=ada&t=<t>`: the parts matter as well.
        for part in v.split(|c: char| !c.is_ascii() || !token_byte(c as u8)) {
            self.candidate(part, sensitive);
            if let Some((_, inner)) = part.trim_end_matches('=').split_once('=') {
                self.candidate(inner, sensitive);
            }
        }
    }

    fn json(&mut self, v: &Value, sensitive: bool) {
        match v {
            Value::String(s) => self.text(s, sensitive),
            Value::Array(a) => a.iter().for_each(|v| self.json(v, sensitive)),
            Value::Object(o) => o
                .iter()
                .for_each(|(k, v)| self.json(v, sensitive || is_secret_name(k))),
            _ => {}
        }
    }

    fn candidate(&mut self, v: &str, sensitive: bool) {
        // An encoded value is judged by what it stands for.
        let plain = percent_decode(v);
        if plain != v && !is_credential(&plain, sensitive) {
            return;
        }
        let room = if self.main { MAX_KNOWN } else { MAX_STORED };
        if self.known.len() < room && v.len() <= 16_384 && is_credential(v, sensitive) {
            let encoded: String = url::form_urlencoded::byte_serialize(v.as_bytes()).collect();
            for s in [v.to_string(), encoded] {
                *self.known.entry(s).or_default() |= self.main;
            }
        }
    }

    fn reindex(&mut self) {
        let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for s in self.known.keys() {
            groups.entry(&s[..PREFIX]).or_default().push(s.clone());
        }
        self.index = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostFirst)
            .build(groups.keys())
            .ok()
            .map(|ac| (ac, groups.into_values().collect()));
    }

    /// The beginnings of the known credentials, the likeliest ones first.
    pub fn prefixes(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        let found = [true, false]
            .into_iter()
            .flat_map(|main| self.known.iter().filter(move |(_, m)| **m == main))
            .map(|(s, _)| &s[..PREFIX]);
        let exact = self.exact.iter().filter(|(_, n)| !self.said.contains(n));
        let exact = exact.map(|(e, _)| e.as_str());
        exact.chain(found).filter(|p| seen.insert(*p)).collect()
    }

    /// How much of a text has to follow a cut for secrets that the cut goes through to be
    /// recognized.
    pub fn spare(&self) -> usize {
        let exact = self.exact.iter().map(|(e, _)| e.len()).max();
        exact.unwrap_or_default().max(ENOUGH)
    }

    /// For the agent.
    pub fn scrub(&self, text: String) -> String {
        let hide = |n| !self.said.contains(&n);
        self.hidden(self.cut(text, hide), hide)
    }

    /// For what is kept. A stored secret that the agent has said is not hidden from it, so its
    /// first half can be left at a cut. That is taken out here too.
    pub fn scrub_all(&self, text: String) -> String {
        let text = self.hidden(self.cut(text, |_| true), |_| true);
        let mut out = String::new();
        let mut parts = text.split('…').peekable();
        while let Some(p) = parts.next() {
            let cut = parts.peek().is_some();
            let half = if cut { self.half_at_the_end(p) } else { 0 };
            out.push_str(&p[..p.len() - half]);
            if half > 0 {
                out.push_str(HIDDEN);
            }
            if cut {
                out.push('…');
            }
        }
        out
    }

    /// How much of the end of a text is the beginning of a stored secret. Two letters are not
    /// enough to tell.
    fn half_at_the_end(&self, text: &str) -> usize {
        let half = |e: &str| {
            let ends = e.char_indices().map(|(i, _)| i).skip(3);
            ends.filter(|i| text.ends_with(&e[..*i])).last()
        };
        let all = self.exact.iter().filter_map(|(e, _)| half(e));
        all.max().unwrap_or(0)
    }

    /// Whether the agent gets to see a hit of a search in a page. It comes with the text before
    /// and after it, in which cuts are not finished.
    pub fn shows(&self, [before, hit, after]: [&str; 3]) -> bool {
        let hide = |n| !self.said.contains(&n);
        let mut text = String::new();
        let mut cuts = Vec::new();
        let mut ends = [0; 2];
        for (i, part) in [before, hit, after].into_iter().enumerate() {
            for (n, s) in part.split(CUT).enumerate() {
                if n % 2 == 0 {
                    text.push_str(s);
                } else {
                    cuts.push((text.len(), s));
                }
            }
            if let Some(end) = ends.get_mut(i) {
                *end = text.len();
            }
        }
        let mut hidden = self.spans(&text, hide);
        for (at, following) in cuts {
            let whole = [&text[..at], following].concat();
            let through = self.spans(&whole, hide).into_iter();
            hidden.extend(
                through
                    .filter(|(a, b)| *a < at && at < *b)
                    .map(|s| (s.0, at)),
            );
        }
        !hidden.iter().any(|(a, b)| *a < ends[1] && ends[0] < *b)
    }

    /// Finishes the cuts that inject.js made: leaves nothing of what follows them, nor of a
    /// secret that begins before one and goes on behind it. Other secrets stay.
    pub fn finish_cuts(&self, text: String) -> String {
        self.cut(text, |n| !self.said.contains(&n))
    }

    fn cut(&self, text: String, hide: impl Fn(usize) -> bool) -> String {
        if !text.contains(CUT) {
            return text;
        }
        let mut out = String::new();
        let mut left = text.as_str();
        while let Some((before, after)) = left.split_once(CUT[0]) {
            let (rest, next) = after.split_once(CUT[1]).unwrap_or((after, ""));
            let whole = [before, rest].concat();
            let at = before.len();
            let through = |(a, b): &(usize, usize)| *a < at && at < *b;
            match self.spans(&whole, &hide).into_iter().find(through) {
                Some((a, _)) => {
                    out.push_str(&whole[..a]);
                    out.push_str(HIDDEN);
                }
                None => out.push_str(before),
            }
            left = next;
        }
        out.push_str(left);
        // One without the other is not ours.
        out.replace(CUT, "")
    }

    fn hidden(&self, text: String, hide: impl Fn(usize) -> bool) -> String {
        let spans = self.spans(&text, hide);
        if spans.is_empty() {
            return text;
        }
        let mut out = String::new();
        let mut at = 0;
        for (a, b) in spans {
            out.push_str(&text[at..a]);
            out.push_str(HIDDEN);
            at = b;
        }
        out.push_str(&text[at..]);
        out
    }

    /// Where the secrets are in a text, in order and without overlaps.
    fn spans(&self, text: &str, hide: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
        let mut all = Vec::new();
        for (e, _) in self.exact.iter().filter(|(_, n)| hide(*n)) {
            all.extend(
                text.match_indices(e.as_str())
                    .map(|(i, m)| (i, i + m.len())),
            );
        }
        if let Some((ac, groups)) = &self.index {
            let mut at = 0;
            for m in ac.find_iter(text) {
                if m.start() < at {
                    continue;
                }
                let here = &text.as_bytes()[m.start()..];
                let common = |s: &String| {
                    here.iter()
                        .zip(s.bytes())
                        .take_while(|(a, b)| **a == *b)
                        .count()
                };
                let Some((len, whole)) = groups[m.pattern().as_usize()]
                    .iter()
                    .map(|s| (common(s), common(s) == s.len()))
                    .max()
                else {
                    continue;
                };
                let after = &here[len..];
                let cut = after.starts_with("…".as_bytes()) || after.starts_with(b"...");
                if !whole && !cut && len < ENOUGH {
                    continue;
                }
                // Partly known means a newer token of the same kind: take all of it.
                let tail = if whole {
                    0
                } else {
                    after.iter().take_while(|b| token_byte(**b)).count()
                };
                at = m.start() + len + tail;
                all.push((m.start(), at));
            }
        }
        if all.len() > 1 {
            all.sort_unstable();
            all.dedup_by(|next, last| {
                let overlaps = next.0 < last.1;
                if overlaps {
                    last.1 = last.1.max(next.1);
                }
                overlaps
            });
        }
        all
    }
}

/// Changes every text in it.
pub(crate) fn each_text(v: &mut Value, f: &impl Fn(String) -> String) {
    match v {
        Value::String(s) => *s = f(std::mem::take(s)),
        Value::Array(a) => a.iter_mut().for_each(|v| each_text(v, f)),
        Value::Object(o) => o.values_mut().for_each(|v| each_text(v, f)),
        _ => {}
    }
}

/// Cookie names like `connect.sid`, `PHPSESSID` or `remember_web`.
fn names_a_session(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    is_secret_name(name)
        || n.ends_with("sid")
        || ["sess", "auth", "login", "remember"]
            .iter()
            .any(|p| n.contains(p))
}

fn token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-_.~+/=%".contains(&b)
}

/// Whether a value is random enough to be a credential. `sensitive` says that where
/// it was found suggests one; identifiers found elsewhere are left readable, since
/// they turn up in ordinary links.
fn is_credential(v: &str, sensitive: bool) -> bool {
    if v.len() < PREFIX || v.starts_with(['/', '.']) || !v.bytes().all(token_byte) {
        return false;
    }
    if looks_like_token(v) {
        return true;
    }
    if !sensitive {
        return false;
    }
    let digits = v.bytes().filter(u8::is_ascii_digit).count();
    let letters = v.bytes().filter(u8::is_ascii_alphabetic).count();
    let hex = v.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    if hex && v.len() >= 24 && digits >= 2 && letters >= 1 {
        return true;
    }
    let run = v
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::len)
        .max()
        .unwrap_or(0);
    let mixed =
        v.bytes().any(|b| b.is_ascii_uppercase()) && v.bytes().any(|b| b.is_ascii_lowercase());
    run >= 12 && letters >= 2 && (digits >= 2 || mixed && run >= 20) && entropy(v) >= 3.0
}

/// Bits per character.
fn entropy(v: &str) -> f64 {
    let mut counts = [0u32; 256];
    v.bytes().for_each(|b| counts[b as usize] += 1);
    let n = v.len() as f64;
    counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| {
            let p = f64::from(*c) / n;
            -p * p.log2()
        })
        .sum()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| s.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_stored_password_is_hidden_in_every_wrapping() {
        let mut s = Secrets::default();
        s.hide("p&ss \"wörd\"");
        for t in [
            "it is p&ss \"wörd\"!",
            r#"{"password":"p&ss \"wörd\""}"#,
            "password=p%26ss+%22w%C3%B6rd%22&x=1",
            "password=p%26ss%20%22w%C3%B6rd%22",
            "<b>p&amp;ss &quot;wörd&quot;</b>",
        ] {
            let shown = s.scrub(t.into());
            assert!(
                shown.contains(HIDDEN) && !shown.contains("wörd") && !shown.contains("w%C3"),
                "{shown}"
            );
        }
    }

    #[test]
    fn hiding_does_not_confirm_a_guess() {
        let mut s = Secrets::default();
        s.hide("sunshine1");
        s.hide("other-secret");
        let page = "you wrote sunshine1, not other-secret";
        assert!(!s.scrub(page.into()).contains("sunshine1"));
        assert!(!s.heard("password1 moonshine") && !s.heard("sun"));
        assert!(s.heard("shine1") && !s.heard("shine1"));
        // Neither in words nor by what is masked in pictures, but it is not kept.
        let shown = s.scrub(page.into());
        assert!(shown.contains("sunshine1") && !shown.contains("other-secret"));
        assert_eq!(s.prefixes(), ["other-secret"]);
        assert!(!s.scrub_all(page.into()).contains("sunshine1"));
        s.hide("sunshine1");
        assert!(s.scrub(page.into()).contains("sunshine1"));
        assert!(s.heard("https://a.test/?q=other%2Dsecret"));
    }

    #[test]
    fn a_full_store_does_not_crowd_out_cookies() {
        let token = |i: u32| format!("ghs_16C7e42F292c6912E7710c838347Ae{i:06}");
        let rows: Value = (0..6000).map(token).collect();
        let mut s = Secrets::default();
        s.learn(&[], [].into_iter(), [&rows].into_iter());
        let late = "zz9k2mfnq8x1c7v5b3t6wd0ypr";
        s.learn(
            &[json!({ "name": "PHPSESSID", "value": late })],
            [].into_iter(),
            [].iter(),
        );
        assert!(!s.scrub(format!("id {late}")).contains("zz9k"));
        assert_eq!(s.prefixes()[0], &late[..PREFIX]);
    }

    fn knowing(cookies: &[(&str, bool)], entries: &[(&str, &str)]) -> Secrets {
        let cookies: Vec<_> = cookies
            .iter()
            .map(|(v, h)| json!({ "name": "x", "value": v, "httpOnly": h }))
            .collect();
        let mut s = Secrets::default();
        s.learn(&cookies, entries.iter().copied(), [].iter());
        s
    }

    #[test]
    fn credentials_are_found_in_every_wrapping() {
        let token = "ghs_16C7e42F292c6912E7710c838347Ae178B4a";
        for cookie in [
            token.to_string(),
            format!("s%3A{token}.c2lnbmF0dXJl"),
            format!("Bearer {token}"),
            format!("v1_prefix:{token}"),
            format!("user=ada&t={token}"),
            format!("%7B%22u%22%3A%22ada%40x.com%22%2C%22tok%22%3A%22{token}%22%7D"),
        ] {
            let s = knowing(&[(&cookie, true)], &[]);
            let shown = s.scrub(format!("your key: {token} ok"));
            assert!(!shown.contains(&token[..12]), "{cookie}: {shown}");
            let short = s.scrub(format!("value={}… x", &token[..25]));
            assert!(!short.contains(&token[..12]), "{cookie}: {short}");
        }
        for id in [
            "550e8400-e29b-41d4-a716-446655440000",
            "f3a9c04b7d21e8f6a5b4c3d2",
            "abcdef0123456789ghij",
            "k%2Fab12cd34ef56gh78%3D%3D",
        ] {
            let s = knowing(&[(id, true)], &[]);
            let plain = percent_decode(id);
            assert_eq!(s.scrub(format!("<{plain}>")), format!("<{HIDDEN}>"), "{id}");
        }
        let s = knowing(
            &[],
            &[(
                "auth",
                r#"{"refreshToken":"550e8400-e29b-41d4-a716-446655440000"}"#,
            )],
        );
        assert_eq!(
            s.scrub("550e8400-e29b-41d4-a716-446655440000".into()),
            HIDDEN
        );
    }

    #[test]
    fn ordinary_values_stay_readable() {
        let s = knowing(
            &[
                ("http://app.localhost:54321/dashboard/home", true),
                ("https%3A%2F%2Fwww.example.com%2Fwelcome", true),
                ("ada.lovelace@example.com", true),
                ("2026-12-28T10:00:00.000Z", true),
                ("production-release-eu-west-2", true),
                ("America/Los_Angeles", true),
                ("en-US,en;q=0.9,de;q=0.8", true),
            ],
            &[
                ("projectId", "550e8400-e29b-41d4-a716-446655440000"),
                ("theme", "high-contrast-dark-mode"),
            ],
        );
        assert!(s.known.is_empty(), "{:?}", s.known);
    }

    #[test]
    fn no_part_of_a_secret_is_left_at_a_cut() {
        const TOKEN: &str = "ghs_16C7e42F292c6912E7710c838347Ae178B4a";
        const PASSWORD: &str = "correct horse battery staple, and quite a few words more";
        let mut s = knowing(&[(TOKEN, true)], &[]);
        assert_eq!(s.spare(), ENOUGH);
        s.hide(PASSWORD);
        assert!(s.spare() >= PASSWORD.len());
        // As inject.js does it.
        let cut = |t: &str, at: usize| {
            let end = t.len().min(at + s.spare());
            let [a, b] = CUT;
            format!("\"{}{a}{}{b}…\" |", &t[..at], &t[at..end])
        };
        for secret in [TOKEN, PASSWORD] {
            let text = format!("Key: {secret} and {}", "so on ".repeat(20));
            for at in 1..text.len() {
                // Several in a line, and what is between them stays.
                let line = [cut(&text, at), cut("only words here", 9), cut(&text, at)].concat();
                let shown = s.scrub(line.clone());
                let part = |n| shown.contains(&secret[..n]);
                assert!(!part(3) && !shown.contains(CUT), "{at}: {shown}");
                assert!(shown.contains("\"only word…\" |"), "{shown}");
                let through = at > 5 && at < 5 + secret.len();
                assert!(!through || shown.starts_with("\"Key: (hidden)…"), "{shown}");
                if at <= 5 {
                    assert!(shown.starts_with(&format!("\"{}…", &text[..at])), "{shown}");
                }
                // Before others are hidden, only what the cut goes through is.
                let whole = s.finish_cuts(line);
                assert_eq!(whole.contains(secret), at >= 5 + secret.len(), "{whole}");
            }
        }
        // A page could only hide something of its own that way.
        let [a, b] = CUT;
        for (t, want) in [
            (format!("x{a}y{b}z"), "xz"),
            (format!("x{b}y"), "xy"),
            (format!("x{a}y"), "x"),
            (format!("ghs_16C7{a}{b}{}", &TOKEN[8..]), HIDDEN),
        ] {
            assert_eq!(s.scrub(t), want);
        }
        assert_eq!(Secrets::default().scrub(format!("x{a}y{b}…")), "x…");
    }

    #[test]
    fn what_the_agent_has_said_is_not_kept_in_half() {
        let mut s = Secrets::default();
        s.hide("correct horse battery");
        assert!(s.heard("correct horse battery"));
        let [a, b] = CUT;
        let shown = s.finish_cuts(format!("it is correct ho{a}rse battery{b}…, so…"));
        // Hiding it would tell the agent that it was right.
        assert_eq!(shown, "it is correct ho…, so…");
        assert_eq!(s.scrub(shown.clone()), shown);
        assert_eq!(s.scrub_all(shown), format!("it is {HIDDEN}…, so…"));
        // Neither are words that only begin alike.
        for t in ["a co…", "correct", "correct, …", "…", "", "cor… is"] {
            let want = t.replace("cor…", &format!("{HIDDEN}…"));
            assert_eq!(s.scrub_all(t.into()), want);
        }
    }

    #[test]
    fn a_search_finds_only_what_is_shown() {
        const TOKEN: &str = "ghs_16C7e42F292c6912E7710c838347Ae178B4a";
        let mut s = knowing(&[(TOKEN, true)], &[]);
        s.hide("correct horse battery");
        let [a, b] = CUT;
        for (before, hit, after, shown) in [
            ("it is ", "corr", "ect horse battery", false),
            ("it is ", "corr", "ect answer", true),
            // Another one near it says nothing about this one.
            ("battery correct horse battery, ", "horse", " riding", true),
            ("horse battery ", "corr", "ect horse battery", false),
            // The cut goes through the secret, after the hit, in it or before it.
            (
                "it is ",
                "corr",
                &format!("ect{a} horse battery{b}…"),
                false,
            ),
            (
                "it is ",
                &format!("corr{a}ect horse battery{b}…"),
                "",
                false,
            ),
            ("", "is", &format!(" corr{a}ect horse battery{b}…"), true),
            (
                &format!("it is corr{a}ect horse battery{b}"),
                "…",
                " so",
                true,
            ),
            (&format!("x{a}{TOKEN}{b}… "), "it", " is", true),
            ("key ", "ghs_16C7", &TOKEN[8..], false),
            (
                "key ",
                "ghs_16C7",
                &format!("{a}{}{b}…", &TOKEN[8..]),
                false,
            ),
            ("", "", "", true),
        ] {
            assert_eq!(
                s.shows([before, hit, after]),
                shown,
                "{before}|{hit}|{after}"
            );
        }
        s.heard("correct horse battery");
        assert!(s.shows(["it is ", "corr", "ect horse battery"]));
    }

    #[test]
    fn a_stored_password_is_hidden_in_addresses() {
        let mut s = Secrets::default();
        s.hide("p@ss (new) \"wörd\"?");
        let mut u = url::Url::parse("http://x.test/").unwrap();
        u.set_path("/a/p@ss (new) \"wörd\"?/b");
        assert_eq!(
            s.scrub(u.to_string()),
            format!("http://x.test/a/{HIDDEN}/b")
        );
        u.set_path("");
        u.set_fragment(Some("a=p@ss (new) \"wörd\"?"));
        assert_eq!(s.scrub(u.to_string()), format!("http://x.test/#a={HIDDEN}"));
        // As browsers write it when a page puts it into a link as it is.
        for (password, link) in [
            ("correct?it's", "/k/correct?it's"),
            ("my {pass}?word", "/k/my%20%7Bpass%7D?word"),
            ("pa^ss#word9", "/k/pa%5Ess#word9"),
            ("it's <me>^", "/k?it%27s%20%3Cme%3E^"),
            ("it's <me>^", "/k#it's%20%3Cme%3E^"),
            ("[ab] cd", "/k/%5Bab%5D%20cd"),
            ("it\\s me", "/k/it/s%20me"),
            ("it\\s?a\\b", "/k/it/s?a\\b"),
        ] {
            let mut s = Secrets::default();
            s.hide(password);
            let shown = s.scrub(link.into());
            assert_eq!(shown, format!("{}{HIDDEN}", &link[..3]), "{password}");
        }
        s.hide("../home");
        assert_eq!(s.scrub("go home".into()), "go home");
    }

    #[test]
    fn a_shared_beginning_is_not_enough() {
        let s = knowing(&[("build2026release99AbCdEf12345678", true)], &[]);
        let text = "see build2026release99 notes".to_string();
        assert_eq!(s.scrub(text.clone()), text);
        // A rotated token with the same header is hidden to its end.
        let old = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhIjoxfQ.c2lnbmF0dXJl";
        let new = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhIjoyfQ.b3RoZXJzaWc";
        let s = knowing(&[(old, true)], &[]);
        assert_eq!(s.scrub(format!("[{new}]")), format!("[{HIDDEN}]"));
    }
}
