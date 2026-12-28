//! Tells sensitive steps from ordinary ones, by what an element is called and by what
//! a request says it does.
//!
//! Two looks at the same thing, because each has a blind spot: a button called
//! "Continue" can place an order, and a request to `/api/x` can be the "Delete" button.

use airlock_vault::Guard;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Payment,
    Delete,
    Send,
    Security,
    Grant,
    SignOut,
    /// A change of no particular kind, for accounts that ask about every one.
    Change,
    Upload,
    /// The agent wants the user to do something in the page.
    Handoff,
}

impl Kind {
    /// Completes "the user has not agreed to …".
    pub fn describe(self) -> &'static str {
        match self {
            Kind::Payment => "a payment or order",
            Kind::Delete => "deleting something",
            Kind::Send => "sending or publishing something",
            Kind::Security => "changing security settings or access",
            Kind::Grant => "granting access",
            Kind::SignOut => "signing out",
            Kind::Change => "a change",
            Kind::Upload => "uploading files",
            Kind::Handoff => "taking over",
        }
    }
}

/// What `facts` in inject.js reports about an element.
pub(crate) struct Element<'a> {
    pub facts: &'a Value,
    /// It is about to be activated with Enter from inside, rather than clicked.
    pub enter: bool,
}

/// Lowercase words, also taking `camelCase` apart.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut lower = false;
    for c in s.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && lower) {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            lower = false;
        }
        if c.is_alphanumeric() {
            lower = c.is_lowercase() || c.is_ascii_digit();
            cur.extend(c.to_lowercase());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Phrases of one or more words. A phrase counts when it starts within the first few
/// words of a label: "Delete draft", but not "Learn how to delete a draft".
const LABELS: &[(Kind, &str)] = &[
    (
        Kind::SignOut,
        "sign out|signout|log out|logout|log off|logoff|abmelden|ausloggen|se déconnecter|déconnexion|cerrar sesión|terminar sessão|disconnetti",
    ),
    (
        Kind::Payment,
        "pay|buy|purchase|checkout|check out|place order|place your order|complete order|submit order|confirm order|order now|\
         book now|confirm booking|complete booking|reserve now|transfer|wire|withdraw|donate|top up|refund|payout|send money|\
         confirm payment|start trial|subscribe now|place bid|bezahlen|kaufen|jetzt kaufen|überweisen|payer|acheter|commander|\
         pagar|comprar|transferir|paga|acquista",
    ),
    (
        Kind::Delete,
        "delete|remove|erase|destroy|purge|deactivate|terminate|uninstall|empty trash|close account|close my account|\
         cancel subscription|cancel plan|cancel membership|cancel order|cancel booking|cancel reservation|wipe|\
         löschen|entfernen|supprimer|effacer|eliminar|borrar|excluir|apagar|elimina|cancella",
    ),
    (
        Kind::Grant,
        "authorize|authorise|allow|grant|approve|accept invitation|accept invite|install app|autorisieren|zulassen|autoriser|autorizar|permitir|autorizza",
    ),
    (
        Kind::Security,
        "change password|update password|reset password|set password|save password|change email|update email|\
         enable two|disable two|turn off two|enable 2fa|disable 2fa|disable mfa|generate token|generate new token|create token|\
         regenerate|generate key|create key|create api|new api key|add ssh|add gpg|add key|add passkey|create secret|add secret|\
         invite|add member|add collaborator|add people|add user|make admin|make owner|change visibility|make public|change role",
    ),
    (
        Kind::Send,
        "send|publish|tweet|post|submit|senden|absenden|veröffentlichen|envoyer|publier|enviar|publicar|invia|pubblica",
    ),
];

/// Scripts without spaces between words, matched anywhere.
const UNSPACED: &[(Kind, &str)] = &[
    (
        Kind::SignOut,
        "退出登录|登出|ログアウト|로그아웃|تسجيل الخروج",
    ),
    (
        Kind::Payment,
        "支付|付款|购买|購入|注文を確定|결제|구매|ادفع|شراء|تحويل",
    ),
    (Kind::Delete, "删除|刪除|削除|삭제|حذف"),
    (Kind::Send, "发送|發送|发布|送信|投稿|보내기|إرسال|نشر"),
];

/// Everyday controls that share a verb with something serious.
const HARMLESS: &[&str] = &[
    "cookie", "cookies", "filter", "filters", "cart", "bag", "basket", "column", "sort", "feedback",
];

fn label(text: &str) -> Option<Kind> {
    let w = words(text);
    if w.is_empty() || w.iter().any(|w| HARMLESS.contains(&w.as_str())) {
        return None;
    }
    let starts = if w.len() <= 5 { w.len() } else { 3 };
    let has = |phrase: &str| {
        let p: Vec<&str> = phrase.split(' ').collect();
        (0..starts).any(|i| {
            w.get(i..i + p.len())
                .is_some_and(|x| x.iter().zip(&p).all(|(a, b)| a == b))
        })
    };
    let find = |list: &[(Kind, &str)], test: &dyn Fn(&str) -> bool| {
        list.iter()
            .find(|(_, all)| all.split('|').any(|p| test(p.trim())))
            .map(|(k, _)| *k)
    };
    find(LABELS, &has).or_else(|| find(UNSPACED, &|p| text.contains(p)))
}

/// What agreeing to a dialog would do. Dialogs ask in whole sentences.
pub(crate) fn dialog(text: &str) -> Option<Kind> {
    let w = words(text);
    (0..w.len()).find_map(|i| label(&w[i..(i + 3).min(w.len())].join(" ")))
}

/// What activating an element would do, going by its looks.
pub(crate) fn element(e: &Element, mode: Guard) -> Option<Kind> {
    let f = e.facts;
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let form = &f["form"];
    let submits = f["submits"] == true || (e.enter && form.is_object());
    if submits && form["hasPayment"] == true {
        return Some(Kind::Payment);
    }
    let posts = submits && form["method"] == "post";
    // A search box is a form too, and its button may say "Submit".
    let asks = submits && !posts && form["scripted"] != true;
    let name = if e.enter && f["submits"] != true {
        // Enter presses the form's own button.
        s(&form["submit"])
    } else {
        s(&f["name"])
    };
    let found = label(&name).or_else(|| {
        // Icons without a name often say what they are in the markup.
        let hint = s(&f["hint"]);
        (words(&name).is_empty() && !hint.is_empty())
            .then(|| label(&hint))
            .flatten()
    });
    let href = s(&f["href"]);
    if !href.is_empty() && f["elsewhere"] == true {
        // Opening a page called "Delete account" does not delete anything yet.
        return get(&href).or(found.filter(|k| *k == Kind::SignOut));
    }
    match found.filter(|k| !asks || *k != Kind::Send) {
        // Outside a form these open an editor more often than they send anything;
        // the request will tell.
        Some(Kind::Send) if !submits && words(&name).first().is_some_and(|w| w == "submit") => None,
        Some(k) => Some(k),
        None if e.enter && f["multiline"] == true && !form.is_object() => Some(Kind::Send),
        None if asks => get(&s(&form["action"])),
        None if posts && mode != Guard::Sensitive => Some(Kind::Change),
        None => None,
    }
}

/// Addresses that do something just by being opened.
pub(crate) fn get(url: &str) -> Option<Kind> {
    let u = url::Url::parse(url).ok()?;
    let last = u.path_segments()?.rfind(|s| !s.is_empty())?.to_lowercase();
    let last = last.split('.').next().unwrap_or_default();
    let flat: String = last.chars().filter(|c| c.is_alphanumeric()).collect();
    match flat.as_str() {
        "logout" | "signout" | "logoff" | "signoff" => Some(Kind::SignOut),
        "unsubscribe" | "deactivate" => Some(Kind::Delete),
        "revoke" => Some(Kind::Security),
        _ => u
            .query_pairs()
            .any(|(k, v)| {
                matches!(&*k, "action" | "do" | "op" | "cmd")
                    && matches!(&*v.to_lowercase(), "delete" | "remove" | "destroy")
            })
            .then_some(Kind::Delete),
    }
}

/// Verbs in addresses and operation names of requests that change something.
const VERBS: &[(Kind, &[&str])] = &[
    (Kind::SignOut, &["logout", "signout", "logoff"]),
    (
        Kind::Payment,
        &[
            "pay",
            "payment",
            "payments",
            "checkout",
            "purchase",
            "purchases",
            "buy",
            "transfer",
            "transfers",
            "withdraw",
            "withdrawal",
            "withdrawals",
            "payout",
            "payouts",
            "refund",
            "refunds",
            "charge",
            "charges",
            "donate",
            "donation",
        ],
    ),
    (
        Kind::Delete,
        &[
            "delete",
            "deleted",
            "remove",
            "destroy",
            "purge",
            "erase",
            "deactivate",
            "terminate",
            "trash",
            "uninstall",
        ],
    ),
    (
        Kind::Grant,
        &["authorize", "authorise", "consent", "grant", "approve"],
    ),
    (
        Kind::Security,
        &[
            "password",
            "passwords",
            "passkey",
            "passkeys",
            "2fa",
            "mfa",
            "totp",
            "invite",
            "invites",
            "invitation",
            "invitations",
            "collaborators",
            "ssh",
            "webhooks",
            "permissions",
            "visibility",
        ],
    ),
    (
        Kind::Send,
        &[
            "send",
            "sendmessage",
            "publish",
            "tweet",
            "tweets",
            "postmessage",
        ],
    ),
];

/// Two words that only mean something together.
const PAIRS: &[(Kind, &str, &[&str])] = &[
    (
        Kind::Payment,
        "order",
        &["place", "create", "submit", "confirm", "complete"],
    ),
    (Kind::Send, "message", &["create", "post", "send", "new"]),
    (Kind::Send, "messages", &["create", "post", "send", "new"]),
    (Kind::Send, "comment", &["create", "add", "post", "new"]),
    (Kind::Send, "post", &["create", "submit", "new"]),
    (
        Kind::Security,
        "token",
        &["create", "generate", "new", "issue"],
    ),
    (Kind::Security, "key", &["create", "generate", "new", "add"]),
    (Kind::Security, "email", &["change", "update"]),
    (Kind::Security, "member", &["add", "create", "update"]),
    (Kind::Security, "role", &["add", "change", "update", "set"]),
];

/// Last words of names that only ask, however serious the rest sounds.
const ASKING: &[&str] = &[
    "search",
    "list",
    "query",
    "get",
    "fetch",
    "validate",
    "validation",
    "preview",
    "estimate",
    "quote",
    "count",
    "status",
    "check",
    "suggest",
    "suggestions",
    "autocomplete",
    "read",
    "seen",
    "view",
    "methods",
    "options",
    "config",
    "log",
    "logs",
    "events",
    "event",
    "metrics",
    "telemetry",
    "track",
    "impression",
    "impressions",
];

fn operation(name: &str) -> Option<Kind> {
    let w = words(name);
    if w.last().is_some_and(|l| ASKING.contains(&l.as_str())) {
        return None;
    }
    let single = VERBS
        .iter()
        .find(|(_, v)| w.iter().any(|w| v.contains(&w.as_str())));
    let pair = PAIRS.iter().find(|(_, noun, verbs)| {
        w.iter().any(|w| w == noun) && w.iter().any(|w| verbs.contains(&w.as_str()))
    });
    single
        .map(|(k, _)| *k)
        .or_else(|| pair.map(|(k, ..)| *k))
        // `chat.postMessage` and the like, once taken apart.
        .or_else(|| (w.join("").contains("postmessage")).then_some(Kind::Send))
}

/// Verdict on a request a page is about to make.
#[derive(Debug, PartialEq)]
pub(crate) enum Write {
    /// Changes nothing, as far as one can tell.
    No,
    /// Changes something ordinary.
    Plain,
    Sensitive(Kind),
}

pub(crate) fn request(method: &str, url: &str, body: Option<&str>) -> Write {
    if matches!(method, "GET" | "HEAD" | "OPTIONS") {
        return Write::No;
    }
    let u = url::Url::parse(url).ok();
    let path = u.as_ref().map(|u| u.path()).unwrap_or_default();
    // Numbers and ids carry no verbs; the end of the path says the most.
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let tail = segments[segments.len().saturating_sub(4)..].join("/");
    if let Some(ops) = body.and_then(graphql) {
        let mut verdict = Write::No;
        for (name, mutation) in ops {
            if !mutation {
                continue;
            }
            if let Some(k) = operation(&name) {
                return Write::Sensitive(k);
            }
            verdict = Write::Plain;
        }
        return verdict;
    }
    if method == "DELETE" {
        return Write::Sensitive(Kind::Delete);
    }
    if let Some(k) = operation(&tail) {
        return Write::Sensitive(k);
    }
    // One address for everything, with the operation in the query or the body.
    let named = |k: &str| {
        matches!(
            k,
            "action" | "method" | "op" | "operation" | "cmd" | "_method"
        )
    };
    let in_query = u
        .iter()
        .flat_map(|u| u.query_pairs())
        .find(|(k, _)| named(k));
    if let Some(k) = in_query.and_then(|(_, v)| operation(&v)) {
        return Write::Sensitive(k);
    }
    if let Some(k) = body.and_then(|b| body_operation(b, named)) {
        return Write::Sensitive(k);
    }
    let last = words(segments.last().copied().unwrap_or_default());
    if last.last().is_some_and(|l| ASKING.contains(&l.as_str())) {
        return Write::No;
    }
    Write::Plain
}

fn body_operation(body: &str, named: impl Fn(&str) -> bool) -> Option<Kind> {
    if body.starts_with('{') {
        let v: Value = serde_json::from_str(body).ok()?;
        return v
            .as_object()?
            .iter()
            .filter(|(k, _)| named(k))
            .find_map(|(_, v)| operation(v.as_str()?));
    }
    if body.len() < 64 * 1024 && !body.contains('\n') {
        return url::form_urlencoded::parse(body.as_bytes())
            .filter(|(k, _)| named(k))
            .find_map(|(_, v)| operation(&v));
    }
    None
}

/// Operations of a GraphQL request as (name, whether it changes anything).
fn graphql(body: &str) -> Option<Vec<(String, bool)>> {
    if !body.starts_with(['{', '[']) {
        return None;
    }
    let v: Value = serde_json::from_str(body).ok()?;
    let one = |v: &Value| -> Option<(String, bool)> {
        let name = v["operationName"].as_str().unwrap_or_default();
        let Some(q) = v["query"].as_str() else {
            // Persisted queries come without their text. The name is all there is, so
            // treat it as a change unless it says otherwise.
            v["extensions"]["persistedQuery"].as_object()?;
            let w = words(name);
            let asks = w.last().is_some_and(|l| ASKING.contains(&l.as_str()))
                || w.first().is_some_and(|f| ASKING.contains(&f.as_str()));
            return Some((name.to_string(), !asks));
        };
        let q = q.trim_start();
        if !q.starts_with(['{', '#'])
            && !["query", "mutation", "subscription", "fragment"]
                .iter()
                .any(|k| q.starts_with(k))
        {
            return None;
        }
        let mutation = q
            .split(['{', '}', '\n'])
            .any(|part| part.trim_start().starts_with("mutation"));
        // The fields say more than a name the client made up.
        let fields = if mutation {
            first_field(q)
        } else {
            String::new()
        };
        Some((format!("{name} {fields}"), mutation))
    };
    match &v {
        Value::Array(a) => a.iter().map(one).collect(),
        v => Some(vec![one(v)?]),
    }
}

fn first_field(q: &str) -> String {
    let at = q.find("mutation").unwrap_or(0);
    let Some(open) = q[at..].find('{') else {
        return String::new();
    };
    q[at + open + 1..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | ' '))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn button(name: &str) -> Option<Kind> {
        let f = json!({ "name": name, "role": "button" });
        element(
            &Element {
                facts: &f,
                enter: false,
            },
            Guard::Sensitive,
        )
    }

    #[test]
    fn labels_are_judged_by_their_verb() {
        for (name, want) in [
            ("Delete", Some(Kind::Delete)),
            (
                "Delete message from Ada about the quarterly report",
                Some(Kind::Delete),
            ),
            ("Pay $40.00", Some(Kind::Payment)),
            ("Place your order", Some(Kind::Payment)),
            ("Yes, send it", Some(Kind::Send)),
            ("Authorize octo-app", Some(Kind::Grant)),
            ("Generate new token", Some(Kind::Security)),
            ("Sign out", Some(Kind::SignOut)),
            ("Konto löschen", Some(Kind::Delete)),
            ("删除邮件", Some(Kind::Delete)),
            ("Allow all cookies", None),
            ("Remove filter", None),
            ("Save", None),
            ("Next", None),
            ("Learn more about how to delete your account", None),
            ("Search", None),
            ("", None),
        ] {
            assert_eq!(button(name), want, "{name}");
        }
    }

    #[test]
    fn forms_and_links_are_judged_by_what_they_do() {
        let check = |f: Value, enter: bool, mode| element(&Element { facts: &f, enter }, mode);
        let form = |method: &str, submit: &str| json!({ "method": method, "action": "https://a.b/x", "submit": submit });
        let s = Guard::Sensitive;
        let submit = |name: &str, f: Value| json!({ "name": name, "submits": true, "form": f });
        assert_eq!(check(submit("Send", form("get", "Send")), false, s), None);
        assert_eq!(
            check(submit("Submit", form("post", "Submit")), false, s),
            Some(Kind::Send)
        );
        assert_eq!(check(submit("Save", form("post", "Save")), false, s), None);
        assert_eq!(
            check(
                submit("Save", form("post", "Save")),
                false,
                Guard::EveryChange
            ),
            Some(Kind::Change)
        );
        let mut card = form("post", "Continue");
        card["hasPayment"] = true.into();
        assert_eq!(
            check(submit("Continue", card), false, s),
            Some(Kind::Payment)
        );
        // Enter in a field presses the form's button.
        let field = json!({ "name": "Amount", "form": form("post", "Transfer") });
        assert_eq!(check(field.clone(), true, s), Some(Kind::Payment));
        assert_eq!(check(field, false, s), None);
        // Enter in a chat box sends.
        let chat = json!({ "name": "Message Ada", "multiline": true });
        assert_eq!(check(chat, true, s), Some(Kind::Send));
        // Forms run by scripts rarely say how they submit.
        let mut app = form("get", "Send");
        app["scripted"] = true.into();
        assert_eq!(check(submit("Send", app), false, s), Some(Kind::Send));
        assert_eq!(
            dialog("Are you sure you want to delete 3 files?"),
            Some(Kind::Delete)
        );
        assert_eq!(dialog("Leave this page?"), None);
        let icon = json!({ "name": "", "hint": "btn-delete-row" });
        assert_eq!(check(icon, false, s), Some(Kind::Delete));
        let link =
            |name: &str, href: &str| json!({ "name": name, "href": href, "elsewhere": true });
        assert_eq!(
            check(link("Delete account", "https://a.b/help/x"), false, s),
            None
        );
        assert_eq!(
            check(link("Leave", "https://a.b/logout?x=1"), false, s),
            Some(Kind::SignOut)
        );
        assert_eq!(
            check(link("Sign out", "https://a.b/s/end"), false, s),
            Some(Kind::SignOut)
        );
    }

    #[test]
    fn requests_are_judged_by_address_and_operation() {
        let r = |m: &str, u: &str, b: Option<&str>| request(m, &format!("https://a.b{u}"), b);
        for (m, u, b, want) in [
            ("GET", "/delete", None, Write::No),
            ("DELETE", "/items/4", None, Write::Sensitive(Kind::Delete)),
            (
                "POST",
                "/api/items/4/delete",
                None,
                Write::Sensitive(Kind::Delete),
            ),
            (
                "POST",
                "/v1/payments",
                None,
                Write::Sensitive(Kind::Payment),
            ),
            ("POST", "/v1/payments/search", None, Write::No),
            ("POST", "/v1/payment/methods", None, Write::No),
            (
                "POST",
                "/api/chat.postMessage",
                None,
                Write::Sensitive(Kind::Send),
            ),
            (
                "POST",
                "/api/createOrder",
                None,
                Write::Sensitive(Kind::Payment),
            ),
            ("POST", "/oauth/token", None, Write::Plain),
            ("POST", "/settings/tokens/new", None, Write::Plain),
            ("PUT", "/profile", None, Write::Plain),
            (
                "POST",
                "/rpc",
                Some(r#"{"method":"deleteUser","params":[]}"#),
                Write::Sensitive(Kind::Delete),
            ),
            (
                "POST",
                "/ajax.php",
                Some("id=4&action=remove"),
                Write::Sensitive(Kind::Delete),
            ),
            (
                "POST",
                "/graphql",
                Some(r#"{"operationName":"Items","query":"query Items { items { deleted } }"}"#),
                Write::No,
            ),
            (
                "POST",
                "/graphql",
                Some(
                    r#"{"operationName":"X","query":"mutation X($i: ID!) { deleteRepo(id: $i) { ok } }"}"#,
                ),
                Write::Sensitive(Kind::Delete),
            ),
            (
                "POST",
                "/graphql",
                Some(
                    r#"{"operationName":"Rename","query":"mutation Rename { rename(id: 1) { ok } }"}"#,
                ),
                Write::Plain,
            ),
            (
                "POST",
                "/graphql",
                Some(
                    r#"{"operationName":"useSendMessageMutation","extensions":{"persistedQuery":{}}}"#,
                ),
                Write::Sensitive(Kind::Send),
            ),
        ] {
            assert_eq!(r(m, u, b), want, "{m} {u} {b:?}");
        }
    }
}
