//! Tells sensitive steps from ordinary ones, by what an element is called and by what
//! a request says it does.
//!
//! Two looks at the same thing, because each has a blind spot: a button called
//! "Continue" can place an order, and a request to `/api/x` can be the "Delete" button.

use std::sync::LazyLock;

use airlock_vault::Guard;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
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
    /// Whether the user can agree to all of this kind at once. Files and handoffs are
    /// different every time, and one more payment or new key is too much to risk.
    pub fn repeats(self) -> bool {
        !matches!(
            self,
            Self::Upload | Self::Handoff | Self::Payment | Self::Security | Self::Grant
        )
    }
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

/// The words of what a person reads, in lowercase.
fn spoken(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The words of a name in code, taking `camelCase` and `addSSHKey` apart.
fn words(s: &str) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    // Whether the word so far has a lowercase letter: "v2Delete" is two words, "2FA" one.
    let mut lower = false;
    for (i, &ch) in c.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| c[i]);
        let after = c.get(i + 1);
        let hump = ch.is_uppercase()
            && (lower
                || before.is_some_and(char::is_uppercase)
                    && after.is_some_and(|a| a.is_lowercase()));
        if (!ch.is_alphanumeric() || hump) && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            lower = false;
        }
        if ch.is_alphanumeric() {
            lower |= ch.is_lowercase();
            cur.extend(ch.to_lowercase());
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

/// Scripts without spaces between words, and Arabic, where "and" and "the" are part of the
/// word behind them. Matched anywhere, in any spelling. A full stop is where a word
/// has to start or end.
const UNSPACED: &[(Kind, &str)] = &[
    (
        Kind::SignOut,
        "退出登录|登出|ログアウト|로그아웃|تسجيل الخروج|تسجيل خروج|سجل الخروج|\
         الخروج من الحساب|الخروج من حسابي",
    ),
    (
        Kind::Payment,
        "支付|付款|购买|購入|注文を確定|결제|구매|ادفع|الدفع.|شراء|اشتري|اشتر الآن|تحويل|تبرع|\
         إتمام الطلب|إكمال الطلب|تأكيد الطلب|اطلب الآن|تأكيد الحجز|إتمام الحجز|احجز الآن|إرسال الأموال|\
         إرسال المال|سحب الأموال|استرداد المبلغ|رد المبلغ|\
         .دفع.|.للدفع.|.سداد.|.سدد.|سحب الرصيد|.حول المبلغ|.حول الأموال|.حول المال.",
    ),
    (
        Kind::Delete,
        "删除|刪除|削除|삭제|حذف|إزالة|مسح الكل|مسح البيانات|إلغاء الاشتراك|إلغاء اشتراك|إلغاء الطلب|\
         إلغاء الحجز|إلغاء العضوية|إلغاء التثبيت|إغلاق الحساب|تعطيل الحساب|إفراغ سلة المهملات|\
         إفراغ سلة المحذوفات|إفراغ المهملات|إغلاق حسابي|تعطيل حسابي|إلغاء طلبي|\
         إلغاء حجزي|إنهاء الاشتراك|إنهاء اشتراك|.محو.|.أزل.|امسح الكل|امسح البيانات",
    ),
    (
        Kind::Grant,
        "السماح|اسمح|تفويض|الموافقة على|منح الإذن|منح الصلاحي|منح الوصول|قبول الدعوة",
    ),
    (
        Kind::Security,
        "تغيير كلمة|تحديث كلمة|تعيين كلمة|حفظ كلمة|تغيير البريد|تحديث البريد|تفعيل المصادقة|\
         تعطيل المصادقة|إيقاف المصادقة|تفعيل التحقق|تعطيل التحقق|إيقاف التحقق|إنشاء مفتاح|إنشاء رمز|\
         إضافة مفتاح|إضافة عضو|إضافة مستخدم|دعوة|.غير كلمة|.غير البريد",
    ),
    (
        Kind::Send,
        "发送|發送|发布|送信|投稿|보내기|إرسال|أرسل|نشر|تغريد.",
    ),
];

/// Everyday things in Arabic that share a verb with something serious. The name often follows
/// what is really meant, "the messages that match the filter", so everything behind the verb has
/// to be known: the thing itself, and words that may stand around it. Without "the".
const HARMLESS_ARABIC: &[(Kind, &str, &str)] = &[
    (
        Kind::Grant,
        "ملفات تعريف|كوكيز",
        "ملفات|تعريف|ارتباط|كوكيز|كل|جميع|استخدام|ضرورية|أساسية",
    ),
    (Kind::Grant, "إشعارات", "إشعارات|كل|جميع"),
    (
        Kind::Grant,
        "شروط|أحكام",
        "شروط|أحكام|والأحكام|وأحكام|والشروط|خدمة|استخدام|وسياسة|خصوصية",
    ),
    (
        Kind::Delete,
        "فلتر|فلاتر|تصفية",
        "فلتر|فلاتر|تصفية|عوامل|عامل|كل|جميع|هذا|هذه",
    ),
    // The word for a cart is also in that for trash.
    (
        Kind::Delete,
        "من سلة",
        "من|سلة|تسوق|مشتريات|منتج|منتجات|سلعة|صنف",
    ),
];

/// Arabic that has one of the words but does not do it: ways to pay, a list of payments,
/// "cannot be refunded" and "do not allow".
const NAMES: &[&str] = &[
    "طرق الدفع",
    "طريقة الدفع",
    "وسائل الدفع",
    "وسيلة الدفع",
    "سجل الدفع",
    "طرق دفع",
    "طريقة دفع",
    "وسائل دفع",
    "وسيلة دفع",
    "لا يمكن استرداد المبلغ",
    "عدم السماح",
];

/// Arabic letters without the signs, and the differences, that people write or leave out as
/// they like.
fn plain_letters(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{640}' | '\u{64b}'..='\u{65f}' | '\u{670}'))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            c => c,
        })
        .collect()
}

static PLAIN_UNSPACED: LazyLock<Vec<(Kind, Vec<String>)>> = LazyLock::new(|| {
    let plain = |all: &str| all.split('|').map(|p| plain_letters(p.trim())).collect();
    UNSPACED.iter().map(|(k, all)| (*k, plain(all))).collect()
});

/// Words that lead up to a deletion without saying what is deleted.
const LEADS: &str = "هل|تريد|ترغب|في|أنت|متأكد|أنك|من|نعم|تأكيد|ا";

/// Whether a verb with `before` and `rest` around it is about an everyday thing and nothing
/// else. For a deletion every word of the text has to be known, also those before the verb.
fn harmless_arabic(kind: Kind, before: &str, rest: &str) -> bool {
    let split = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    };
    let known = |list: &str, w: &str| list.split('|').any(|k| k == w);
    if kind == Kind::Delete
        && !split(before)
            .iter()
            .all(|w| known(&plain_letters(LEADS), w))
    {
        return false;
    }
    // "Delete all by the filter" is not about the filter, nor is "delete everything".
    let the: &[&str] = match kind {
        Kind::Delete => &["ال"],
        _ => &["بال", "لل", "ال", "ب", "ل"],
    };
    let bare = |w: String| match the.iter().find_map(|p| w.strip_prefix(p)) {
        Some(cut) if w != "الكل" => cut.to_string(),
        _ => w,
    };
    let rest: Vec<_> = split(rest).into_iter().map(bare).collect();
    let all = format!(" {} ", rest.join(" "));
    HARMLESS_ARABIC.iter().any(|(k, things, around)| {
        let around = plain_letters(around);
        *k == kind
            && rest.iter().all(|w| known(&around, w))
            && plain_letters(things)
                .split('|')
                .any(|t| all.contains(&format!(" {t} ")))
    })
}

fn unspaced(text: &str) -> Option<Kind> {
    let whole = plain_letters(text);
    let mut text = whole.clone();
    for n in NAMES {
        text = text.replace(&plain_letters(n), " ");
    }
    PLAIN_UNSPACED.iter().find_map(|(k, all)| {
        // What is deleted may be one of the names.
        let text = if *k == Kind::Delete { &whole } else { &text };
        let serious = |p: &String| {
            let (starts, p) = p.strip_prefix('.').map_or((false, &**p), |p| (true, p));
            let (ends, p) = p.strip_suffix('.').map_or((false, p), |p| (true, p));
            text.match_indices(p).any(|(i, _)| {
                let (before, rest) = (&text[..i], &text[i + p.len()..]);
                let word = before.trim_end_matches(char::is_alphabetic);
                let inside = starts && !PREFIXES.contains(&&before[word.len()..])
                    || ends && rest.starts_with(char::is_alphabetic);
                !inside && !harmless_arabic(*k, before, rest)
            })
        };
        all.iter().any(serious).then_some(*k)
    })
}

/// "And", "so", "to", "by" and "the", which are written as part of the next word.
const PREFIXES: &[&str] = &["", "و", "ف", "ل", "ب", "ال", "لل", "وال"];

/// Everyday controls that share a verb with something serious, when the word follows
/// the verb closely: "Allow all cookies", but not "Delete account and cookies".
const HARMLESS: &[(&str, &[Kind])] = &[
    ("cookie", &[Kind::Grant]),
    ("cookies", &[Kind::Grant]),
    ("filter", &[Kind::Delete, Kind::Send]),
    ("filters", &[Kind::Delete, Kind::Send]),
    ("column", &[Kind::Delete]),
    ("sort", &[Kind::Delete]),
    ("cart", &[Kind::Delete]),
    ("bag", &[Kind::Delete]),
    ("basket", &[Kind::Delete]),
    ("feedback", &[Kind::Send]),
    ("file", &[Kind::Payment]),
    ("files", &[Kind::Payment]),
    ("history", &[Kind::Payment]),
    ("later", &[Kind::Payment]),
    ("notifications", &[Kind::Grant]),
];

/// Labels that say something only when they stand alone.
const ALONE: &[(Kind, &str)] = &[
    (Kind::Payment, "order"),
    (Kind::Delete, "empty"),
    (Kind::SignOut, "خروج"),
    (Kind::SignOut, "الخروج"),
];

/// Words that only lead up to what a button does.
const FILLERS: &[&str] = &[
    "yes",
    "i",
    "am",
    "m",
    "sure",
    "ok",
    "okay",
    "confirm",
    "please",
    "and",
    "want",
    "to",
    "click",
    "just",
    "now",
    "really",
    "understand",
    "my",
];

fn label(text: &str) -> Option<Kind> {
    judge(&spoken(text)).or_else(|| unspaced(text))
}

fn judge(all: &[String]) -> Option<Kind> {
    if let [one] = all
        && let Some((k, _)) = ALONE.iter().find(|(_, w)| w == one)
    {
        return Some(*k);
    }
    let fill = all.iter().take_while(|w| FILLERS.contains(&w.as_str()));
    let rest = &all[fill.count()..];
    // "Confirm order" is a phrase of its own.
    [all, rest].into_iter().find_map(|w| {
        let starts = if w.len() <= 5 { w.len() } else { 3 };
        let has = |phrase: &str| {
            let p: Vec<&str> = phrase.split(' ').collect();
            (0..starts).find_map(|i| {
                let same = w.get(i..i + p.len())?.iter().zip(&p).all(|(a, b)| a == b);
                same.then_some(i + p.len())
            })
        };
        LABELS.iter().find_map(|(k, phrases)| {
            phrases.split('|').find_map(|p| {
                let end = has(p.trim())?;
                let next = &w[end..(end + 3).min(w.len())];
                let harmless = HARMLESS
                    .iter()
                    .any(|(h, kinds)| kinds.contains(k) && next.iter().any(|w| w == h));
                (!harmless).then_some(*k)
            })
        })
    })
}

/// What agreeing to a dialog would do. Dialogs ask in whole sentences.
pub(crate) fn dialog(text: &str) -> Option<Kind> {
    let w = spoken(text);
    (0..w.len())
        .find_map(|i| judge(&w[i..(i + 3).min(w.len())]))
        .or_else(|| label(text))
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
        (spoken(&name).is_empty() && !hint.is_empty())
            .then(|| judge(&words(&hint)))
            .flatten()
    });
    let href = s(&f["href"]);
    if !href.is_empty() && f["elsewhere"] == true {
        // Opening a page called "Delete account" does not delete anything yet.
        return get(&href, true).or(found.filter(|k| *k == Kind::SignOut));
    }
    match found.filter(|k| !asks || *k != Kind::Send) {
        // Outside a form these open an editor more often than they send anything;
        // the request will tell.
        Some(Kind::Send) if !submits && spoken(&name).first().is_some_and(|w| w == "submit") => {
            None
        }
        Some(k) => Some(k),
        None if e.enter && f["multiline"] == true && !form.is_object() => Some(Kind::Send),
        None if asks => get(&s(&form["action"]), true),
        None if posts && mode != Guard::Sensitive => Some(Kind::Change),
        None => None,
    }
}

/// Addresses that do something just by being asked for. `opened` tells a page from what
/// a script fetches: `/items/4/delete` as a page usually asks first.
pub(crate) fn get(url: &str, opened: bool) -> Option<Kind> {
    let u = url::Url::parse(url).ok()?;
    let does = |word: &str| -> Option<Kind> {
        let flat: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
        match &*flat.to_lowercase() {
            "logout" | "signout" | "logoff" | "signoff" => Some(Kind::SignOut),
            "unsubscribe" | "deactivate" => Some(Kind::Delete),
            "revoke" => Some(Kind::Security),
            _ => None,
        }
    };
    let deletes = |word: &str| {
        matches!(&*word.to_lowercase(), "delete" | "remove" | "destroy").then_some(Kind::Delete)
    };
    let last = u
        .path_segments()
        .and_then(|mut p| p.rfind(|s| !s.is_empty()));
    let last = last
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default();
    // Opening such an address mostly shows a page that asks again, unless it already
    // carries the answer.
    let answered = || {
        u.query_pairs().any(|(k, v)| {
            matches!(&*k, "confirm" | "confirmed") && !matches!(&*v, "" | "0" | "false" | "no")
                || matches!(&*k, "token" | "_token" | "csrf" | "nonce" | "_wpnonce")
        })
    };
    let approves = |word: &str| {
        let w = words(word);
        let first = w.first().map(String::as_str);
        if w == ["approve"] || w == ["authorize"] {
            return Some(Kind::Grant);
        }
        kind_of(&w).filter(|_| matches!(first, Some("confirm" | "delete" | "remove")))
    };
    does(last)
        .or_else(|| deletes(last).filter(|_| !opened || answered()))
        .or_else(|| approves(last).filter(|_| answered()))
        .or_else(|| {
            u.query_pairs()
                .filter(|(k, _)| names_operation(k))
                .find_map(|(_, v)| does(&v).or_else(|| deletes(&v)))
        })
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
    (Kind::Send, &["send", "publish"]),
];

/// Two words that only mean something together. The first is a noun, plural or not.
const PAIRS: &[(Kind, &str, &[&str])] = &[
    (
        Kind::Payment,
        "order",
        &["place", "create", "submit", "confirm", "complete", "new"],
    ),
    (Kind::Delete, "order", &["cancel"]),
    (Kind::Delete, "booking", &["cancel"]),
    (Kind::Delete, "account", &["close", "cancel"]),
    (Kind::Delete, "subscription", &["cancel", "end"]),
    (Kind::Delete, "membership", &["cancel", "end"]),
    (Kind::Send, "tweet", &["create", "post", "new"]),
    (Kind::Send, "message", &["create", "post", "send", "new"]),
    (Kind::Send, "comment", &["create", "add", "post", "new"]),
    (Kind::Send, "post", &["create", "submit", "new"]),
    (
        Kind::Security,
        "token",
        &["create", "generate", "new", "issue", "add"],
    ),
    (Kind::Security, "key", &["create", "generate", "new", "add"]),
    (
        Kind::Security,
        "email",
        &["change", "update", "settings", "account", "profile"],
    ),
    (Kind::Security, "link", &["share", "sharing"]),
    (Kind::Security, "member", &["add", "create", "update"]),
    (Kind::Security, "role", &["add", "change", "update", "set"]),
];

/// Words that are written in several ways.
const JOINED: &[(Kind, &str)] = &[
    (Kind::Send, "postmessage"),
    (Kind::Payment, "checkout"),
    (Kind::SignOut, "logout"),
    (Kind::SignOut, "signout"),
];

/// Collections to which adding something has an effect beyond the account.
const COLLECTIONS: &[(Kind, &[&str])] = &[
    (
        Kind::Send,
        &[
            "message", "messages", "comment", "comments", "replies", "tweets",
        ],
    ),
    (Kind::Payment, &["orders"]),
    (Kind::Security, &["keys", "tokens"]),
];

/// First words of names that only ask.
const ASKS_FIRST: &[&str] = &[
    "get",
    "list",
    "fetch",
    "search",
    "query",
    "validate",
    "preview",
    "estimate",
    "count",
    "suggest",
    "autocomplete",
    "read",
    "view",
    "check",
    "track",
    "is",
    "has",
    "can",
    "find",
    "load",
];

/// Last words of names that only ask, however serious the rest sounds.
const ASKS_LAST: &[&str] = &[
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
    "strength",
    "availability",
    "available",
];

/// Reports about the visitor.
const TELEMETRY: &[&str] = &[
    "log",
    "logs",
    "event",
    "events",
    "metrics",
    "telemetry",
    "track",
    "impression",
    "impressions",
    "analytics",
];

/// Last words of addresses that look something up, with the question in the body.
const LOOKS_UP: &[&str] = &[
    "search",
    "query",
    "autocomplete",
    "suggest",
    "suggestions",
    "typeahead",
    "lookup",
    "list",
    "count",
];

/// First words that say something is done, whatever comes last: "deleteEvent".
const IMPERATIVE: &[&str] = &[
    "delete",
    "remove",
    "destroy",
    "purge",
    "erase",
    "deactivate",
    "terminate",
    "uninstall",
    "send",
    "publish",
    "place",
    "create",
    "submit",
    "confirm",
    "add",
    "generate",
    "update",
    "change",
    "set",
    "invite",
    "authorize",
    "authorise",
    "approve",
    "grant",
    "pay",
    "buy",
    "transfer",
    "withdraw",
];

fn asks(w: &[String]) -> bool {
    let (Some(first), Some(last)) = (w.first(), w.last()) else {
        return false;
    };
    let any = |list: &[&str], w: &String| list.contains(&w.as_str());
    // "checkOut" does not check anything.
    if JOINED.iter().any(|(_, j)| w.concat() == *j) {
        return false;
    }
    any(ASKS_FIRST, first)
        || any(TELEMETRY, last)
            && (matches!(&**first, "send" | "publish") || !any(IMPERATIVE, first))
        || any(ASKS_LAST, last) && (w.len() == 1 || !any(IMPERATIVE, first))
}

/// What words from a name or an address say is done.
fn kind_of(w: &[String]) -> Option<Kind> {
    let has = |word: &str| w.iter().any(|w| w == word);
    let single = VERBS.iter().find(|(_, v)| v.iter().any(|v| has(v)));
    let pair = PAIRS.iter().find(|(_, noun, verbs)| {
        // The verb is another word than the noun: "post" is both.
        let at = w
            .iter()
            .position(|w| w.strip_suffix('s').unwrap_or(w) == *noun);
        at.is_some_and(|at| {
            let mut others = w.iter().enumerate().filter(|(i, _)| *i != at);
            others.any(|(_, w)| verbs.contains(&w.as_str()))
        })
    });
    let joined = || {
        JOINED
            .iter()
            .find(|(_, j)| w.windows(2).any(|p| p.concat() == *j) || has(j))
    };
    single
        .map(|(k, _)| *k)
        .or_else(|| pair.map(|(k, ..)| *k))
        .or_else(|| joined().map(|(k, _)| *k))
}

fn operation(name: &str) -> Option<Kind> {
    let w = words(name);
    if asks(&w) { None } else { kind_of(&w) }
}

/// What the end of an address says is done.
fn path_kind(tail: &[String], last: &[String]) -> Option<Kind> {
    let has = |list: &[&str]| tail.iter().any(|w| list.contains(&w.as_str()));
    let ends = |list: &[&str]| last.iter().any(|w| list.contains(&w.as_str()));
    let serious = |list: &[&str]| {
        let rest = tail.iter().filter(|w| !list.contains(&w.as_str()));
        kind_of(&rest.cloned().collect::<Vec<_>>())
    };
    match kind_of(tail)? {
        // Signing in, taking something out of the cart, uploading in pieces, and the
        // steps of a checkout before the last one.
        Kind::Security if has(&["login", "signin"]) => serious(&["password"]),
        Kind::Delete if has(&["cart", "basket", "wishlist"]) => {
            serious(&["delete", "remove", "destroy"])
        }
        Kind::Payment if has(&["upload", "uploads", "chunk"]) => {
            serious(&["transfer", "transfers"])
        }
        Kind::Payment
            if ends(&[
                "address", "shipping", "delivery", "coupon", "contact", "email",
            ]) =>
        {
            serious(&["checkout"])
        }
        k => Some(k),
    }
}

/// Whether a request replaces a password or an address that can reset one.
fn changes_login(r: &Request, tail: &[String], fields: &[(String, String)]) -> bool {
    let own = |w: &String| {
        matches!(
            &**w,
            "me" | "user" | "users" | "account" | "profile" | "settings"
        )
    };
    let edits = matches!(r.method, "PUT" | "PATCH");
    fields.iter().any(|(k, _)| {
        let k = words(k);
        let has = |list: &[&str]| k.iter().any(|w| list.contains(&w.as_str()));
        has(&["password", "passwd"]) && (edits || has(&["new", "confirmation"]))
            || edits && k == ["email"] && tail.iter().any(own)
    })
}

/// Fields that say which operation is meant, where one address serves many.
fn names_operation(key: &str) -> bool {
    matches!(
        &*key.to_lowercase(),
        "action"
            | "method"
            | "op"
            | "operation"
            | "operationname"
            | "cmd"
            | "command"
            | "do"
            | "func"
            | "function"
            | "_method"
    )
}

/// Verdict on a request a page is about to make.
#[derive(Debug, PartialEq)]
pub(crate) enum Write {
    /// Changes nothing, as far as one can tell.
    No,
    /// Reports about the visitor.
    Telemetry,
    /// Changes something ordinary.
    Plain,
    Sensitive(Kind),
}

pub(crate) struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub body: Option<&'a str>,
    /// Whether a page is loaded, rather than data by a script.
    pub opened: bool,
}

pub(crate) fn request(r: &Request) -> Write {
    if matches!(r.method, "GET" | "HEAD" | "OPTIONS") {
        return get(r.url, r.opened).map_or(Write::No, Write::Sensitive);
    }
    let u = url::Url::parse(r.url).ok();
    let path = u.as_ref().map(|u| u.path()).unwrap_or_default();
    let fields = r.body.map(fields).unwrap_or_default();
    let query: Vec<(String, String)> = u
        .iter()
        .flat_map(|u| u.query_pairs())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if r.method == "DELETE" {
        return Write::Sensitive(Kind::Delete);
    }
    // Numbers and ids carry no verbs; the end of the path says the most.
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let tail = words(&segments[segments.len().saturating_sub(6)..].join("/"));
    let last = words(segments.last().copied().unwrap_or_default());
    let does = path_kind(&tail, &last).filter(|_| !asks(&last));
    if let Some(ops) = graphql(r.body.unwrap_or_default(), &fields, &query) {
        if let Some(k) = ops.iter().find_map(|name| operation(name)).or(does) {
            return Write::Sensitive(k);
        }
        return if ops.is_empty() {
            Write::No
        } else {
            Write::Plain
        };
    }
    if changes_login(r, &tail, &fields) {
        return Write::Sensitive(Kind::Security);
    }
    // One address for everything, with the operation in the query or the body.
    let mut named = query.iter().chain(&fields);
    let named = named.find_map(|(k, v)| names_operation(k).then(|| operation(v)).flatten());
    if let Some(k) = named {
        return Write::Sensitive(k);
    }
    let ends = |list: &[&str]| last.last().is_some_and(|l| list.contains(&l.as_str()));
    if !asks(&last) {
        if let Some(k) = does {
            return Write::Sensitive(k);
        }
        if let (true, [one]) = (r.method == "POST", &*last)
            && let Some((k, _)) = COLLECTIONS.iter().find(|(_, c)| c.contains(&one.as_str()))
        {
            return Write::Sensitive(*k);
        }
    } else if ends(TELEMETRY) {
        return Write::Telemetry;
    } else if r.method == "POST"
        && ends(LOOKS_UP)
        && !tail.iter().any(|w| IMPERATIVE.contains(&w.as_str()))
    {
        return Write::No;
    }
    Write::Plain
}

/// The fields of a request body, however it is written.
pub(crate) fn fields(body: &str) -> Vec<(String, String)> {
    const MOST: usize = 200;
    let body = body.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if body.starts_with(['{', '[']) {
        let Ok(v) = serde_json::from_str::<Value>(body) else {
            return Vec::new();
        };
        let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
        let all = match &v {
            Value::Array(a) => a.iter().filter_map(Value::as_object).collect(),
            v => v.as_object().into_iter().collect::<Vec<_>>(),
        };
        let all = all.into_iter().flatten();
        return all.take(MOST).map(|(k, v)| (k.clone(), text(v))).collect();
    }
    if let Some(boundary) = body
        .lines()
        .next()
        .filter(|l| l.len() > 2 && l.starts_with("--"))
    {
        let parts = body.split(boundary.trim_end()).skip(1).take(MOST);
        return parts
            .filter_map(|p| {
                let (head, value) = p.split_once("\r\n\r\n").or_else(|| p.split_once("\n\n"))?;
                let name = head.split_once("name=\"")?.1.split('"').next()?;
                // The content of a file says nothing about what is asked for.
                let value = match head.split_once("filename=\"") {
                    Some((_, f)) => f.split('"').next()?,
                    None => value.trim_end_matches(['\r', '\n']),
                };
                Some((name.to_string(), value.to_string()))
            })
            .collect();
    }
    url::form_urlencoded::parse(body.as_bytes())
        .take(MOST)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .filter(|(k, _)| k.len() < 200)
        .collect()
}

/// What the mutations of a GraphQL request do; empty if it only reads. `None` if it is
/// no GraphQL.
fn graphql(
    body: &str,
    fields: &[(String, String)],
    query: &[(String, String)],
) -> Option<Vec<String>> {
    let body = body.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if body.starts_with(['{', '[']) {
        if let Ok(v) = serde_json::from_str::<Value>(body) {
            return operations(&v);
        }
        // As `application/graphql`.
        return is_graphql(body).then(|| mutations(body));
    }
    if is_graphql(body) && body.contains('{') {
        return Some(mutations(body));
    }
    let field = |name: &str| {
        let mut all = fields.iter().chain(query);
        all.find(|(k, _)| k == name).map(|(_, v)| v)
    };
    // With files, the operation is one field among others.
    if let Some(o) = field("operations") {
        return operations(&serde_json::from_str(o).ok()?);
    }
    let q = field("query").filter(|q| is_graphql(q) && q.contains('{'))?;
    let mut ops = mutations(q);
    if !ops.is_empty() {
        ops.extend(field("operationName").cloned());
    }
    Some(ops)
}

fn is_graphql(q: &str) -> bool {
    let q = q.trim_start();
    q.starts_with(['{', '#'])
        || ["query", "mutation", "subscription", "fragment"]
            .iter()
            .any(|k| {
                q.strip_prefix(k)
                    .is_some_and(|r| !r.starts_with(char::is_alphanumeric))
            })
}

/// The same for the usual JSON form, alone or in a batch.
fn operations(v: &Value) -> Option<Vec<String>> {
    if let Value::Array(a) = v {
        let all: Vec<_> = a.iter().map(operations).collect::<Option<_>>()?;
        return (!all.is_empty()).then(|| all.concat());
    }
    let name = v["operationName"].as_str().unwrap_or_default();
    let Some(q) = v["query"].as_str() else {
        // Persisted queries come without their text. The name is all there is, so
        // treat it as a change unless it says otherwise.
        v["extensions"]["persistedQuery"].as_object()?;
        let reads = asks(&words(name));
        return Some(if reads { Vec::new() } else { vec![name.into()] });
    };
    if !is_graphql(q) || !q.contains('{') {
        return None;
    }
    let mut ops = mutations(q);
    // A search for "{x}" is not a query. Only what looks like nothing else is one.
    let known = |k: &String| {
        matches!(
            &**k,
            "query" | "variables" | "operationName" | "extensions" | "id"
        )
    };
    if ops.is_empty() && !v.as_object()?.keys().all(known) {
        return None;
    }
    if !ops.is_empty() {
        ops.push(name.into());
    }
    Some(ops)
}

/// The fields a GraphQL document's mutations call: those at the top, through fragments
/// too, and deeper ones that take arguments, for APIs that group their mutations.
fn mutations(q: &str) -> Vec<String> {
    #[derive(Default)]
    struct Definition {
        head: Vec<String>,
        fields: Vec<String>,
        spreads: Vec<String>,
    }
    let c: Vec<char> = q.chars().collect();
    let mut all: Vec<Definition> = Vec::new();
    let mut now = Definition::default();
    // One entry per open brace: whether it opened a deeper level, or only a condition.
    let mut open: Vec<bool> = Vec::new();
    let mut inline = false;
    let mut last: Option<(String, usize)> = None;
    let mut i = 0;
    while i < c.len() {
        let depth = open.iter().filter(|o| **o).count();
        match c[i] {
            '#' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '"' => i = after_string(&c, i),
            '(' => {
                if let Some((name, d)) = &last
                    && *d > 1
                {
                    now.fields.push(name.clone());
                }
                let mut level = 0;
                while i < c.len() {
                    match c[i] {
                        '"' => {
                            i = after_string(&c, i);
                            continue;
                        }
                        '(' => level += 1,
                        ')' => level -= 1,
                        _ => {}
                    }
                    i += 1;
                    if level == 0 {
                        break;
                    }
                }
            }
            '{' => {
                open.push(!std::mem::take(&mut inline) || depth == 0);
                last = None;
                i += 1;
            }
            '}' => {
                open.pop();
                if open.is_empty() {
                    all.push(std::mem::take(&mut now));
                }
                last = None;
                i += 1;
            }
            ':' => {
                // What came before was only an alias.
                if last.take().is_some_and(|(_, d)| d == 1) {
                    now.fields.pop();
                }
                i += 1;
            }
            '@' => {
                i += 1;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
            }
            '.' => {
                while i < c.len() && (c[i] == '.' || c[i].is_whitespace()) {
                    i += 1;
                }
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                let name: String = c[start..i].iter().collect();
                if name == "on" {
                    while i < c.len() && !matches!(c[i], '{' | '@') {
                        i += 1;
                    }
                }
                if name == "on" || name.is_empty() {
                    inline = true;
                } else if depth == 1 {
                    now.spreads.push(name);
                }
            }
            ch if ch.is_alphanumeric() || ch == '_' => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                let name: String = c[start..i].iter().collect();
                match depth {
                    0 => now.head.push(name),
                    1 => {
                        now.fields.push(name.clone());
                        last = Some((name, 1));
                    }
                    d => last = Some((name, d)),
                }
            }
            _ => i += 1,
        }
    }
    // Cut short or malformed: better to judge what there is.
    all.push(now);
    let mut found = Vec::new();
    let mut spreads: Vec<&String> = Vec::new();
    for d in all
        .iter()
        .filter(|d| d.head.first().is_some_and(|h| h == "mutation"))
    {
        // The fields say more than a name the client made up, which counts as well.
        found.push(d.head[1..].join(" "));
        found.extend(d.fields.iter().cloned());
        spreads.extend(&d.spreads);
    }
    let mut seen = std::collections::HashSet::new();
    while let Some(name) = spreads.pop() {
        if !seen.insert(name) {
            continue;
        }
        let is_it = |d: &&Definition| {
            d.head.first().is_some_and(|h| h == "fragment") && d.head.get(1) == Some(name)
        };
        for d in all.iter().filter(is_it) {
            found.extend(d.fields.iter().cloned());
            spreads.extend(&d.spreads);
        }
    }
    found
}

/// The index after a string that starts at `i`.
fn after_string(c: &[char], mut i: usize) -> usize {
    let block = c[i..].starts_with(&['"'; 3]);
    let end: &[char] = if block { &['"'; 3] } else { &['"'] };
    i += end.len();
    while i < c.len() && !c[i..].starts_with(end) {
        i += if c[i] == '\\' { 2 } else { 1 };
    }
    (i + end.len()).min(c.len())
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
            ("إتمام الطلب", Some(Kind::Payment)),
            ("المتابعة إلى الدفع", Some(Kind::Payment)),
            ("طرق الدفع", None),
            ("إزالة الحساب", Some(Kind::Delete)),
            ("احذف الحساب وعوامل أخرى", Some(Kind::Delete)),
            ("إزالة المنتج من السلة", None),
            ("حذف الفلتر", None),
            ("حذف نهائي من سلة المحذوفات", Some(Kind::Delete)),
            ("حذف نهائي من السلة", Some(Kind::Delete)),
            ("حذف السلسلة", Some(Kind::Delete)),
            (
                "هذا الإجراء نهائي. هل تريد حذف هذا من السلة؟",
                Some(Kind::Delete),
            ),
            (
                "هذا الإجراء نهائي. هل تريد حذف المنتج من السلة؟",
                Some(Kind::Delete),
            ),
            ("سلة المحذوفات: حذف من السلة", Some(Kind::Delete)),
            (
                "لا يمكن استعادة الملفات بعد ذلك. هل تريد حذف هذا من السلة؟",
                Some(Kind::Delete),
            ),
            ("المستخدمون المطابقون: حذف التصفية", Some(Kind::Delete)),
            ("حذف الكل بالفلتر", Some(Kind::Delete)),
            ("احذف الكل بالتصفية", Some(Kind::Delete)),
            ("حذف كل هذه بالفلتر", Some(Kind::Delete)),
            ("حذف الكل للفلتر", Some(Kind::Delete)),
            ("حذف الكل الفلتر", Some(Kind::Delete)),
            ("حذف طريقة الدفع من السلة", Some(Kind::Delete)),
            ("حذف سجل الدفع من السلة", Some(Kind::Delete)),
            ("ومحو البيانات", Some(Kind::Delete)),
            ("احذف الفلتر", None),
            ("هل تريد حذف المنتج من السلة؟", None),
            ("منازل", None),
            ("تأكيد ودفع", Some(Kind::Payment)),
            ("لدفع الفاتورة", Some(Kind::Payment)),
            ("متابعة السداد", Some(Kind::Payment)),
            ("لسداد الفاتورة", Some(Kind::Payment)),
            ("وحوّل المبلغ", Some(Kind::Payment)),
            ("دفع150", Some(Kind::Payment)),
            ("وغيّر كلمة المرور", Some(Kind::Security)),
            ("حذف الملفات من سلة النفايات", Some(Kind::Delete)),
            ("حذف الملف من سلة إعادة التدوير", Some(Kind::Delete)),
            ("حذف الملفات من السلة", Some(Kind::Delete)),
            ("حذف الرسائل المطابقة للفلتر", Some(Kind::Delete)),
            ("حذف كل المستخدمين المطابقين للفلتر", Some(Kind::Delete)),
            ("حذف الفلتر ثم الحساب", Some(Kind::Delete)),
            ("حذف الفلتر والحساب", Some(Kind::Delete)),
            ("حذف قاعدة بيانات التصفية", Some(Kind::Delete)),
            ("إغلاق حسابي", Some(Kind::Delete)),
            ("إلغاء طلبي", Some(Kind::Delete)),
            ("إنهاء الاشتراك", Some(Kind::Delete)),
            ("محو البيانات", Some(Kind::Delete)),
            ("أزل الحساب", Some(Kind::Delete)),
            ("مسح جميع عوامل التصفية", None),
            ("إزالة من سلة التسوق", None),
            ("أزل الفلتر", None),
            ("المحور", None),
            ("إضافة طريقة دفع", None),
            ("الموافقة على شروط الخدمة وسياسة الخصوصية", None),
            ("السماح بالإشعارات", None),
            ("السماح للتطبيق بالوصول إلى الإشعارات", Some(Kind::Grant)),
            ("الموافقة على شروط القرض", Some(Kind::Grant)),
            ("دفع", Some(Kind::Payment)),
            ("دفع الآن", Some(Kind::Payment)),
            ("دفع 150 ريال", Some(Kind::Payment)),
            ("المتابعة للدفع", Some(Kind::Payment)),
            ("سداد الفاتورة", Some(Kind::Payment)),
            ("سحب الرصيد", Some(Kind::Payment)),
            ("حوّل المبلغ", Some(Kind::Payment)),
            ("غيّر كلمة المرور", Some(Kind::Security)),
            ("الخروج من الحساب", Some(Kind::SignOut)),
            ("حذف المراسلة", Some(Kind::Delete)),
            ("حذف الحساب والسلة", Some(Kind::Delete)),
            ("حذف الرسالة وإزالة الفلتر", Some(Kind::Delete)),
            ("إفراغ سلة المهملات", Some(Kind::Delete)),
            ("إلغاء اشتراكي", Some(Kind::Delete)),
            ("ازاله الحساب", Some(Kind::Delete)),
            ("إرسال الملاحظات إلى العميل", Some(Kind::Send)),
            ("الموافقة على الشروط والأحكام", None),
            ("الموافقة على طلب الوصول", Some(Kind::Grant)),
            ("عرض الدفعات", None),
            ("سجل الدفع", None),
            ("التغريدات", None),
            ("خروج", Some(Kind::SignOut)),
            ("تغيير كلمة المرور", Some(Kind::Security)),
            ("السماح للتطبيق", Some(Kind::Grant)),
            ("السماح بجميع ملفات تعريف الارتباط", None),
            ("عدم السماح", None),
            ("سجّل الخروج", Some(Kind::SignOut)),
            ("ارسال", Some(Kind::Send)),
            ("أرسل الرسالة", Some(Kind::Send)),
            ("الرسائل المرسلة", None),
            ("الاشتراكات", None),
            ("التالي", None),
            ("حفظ", None),
            ("Disable 2FA", Some(Kind::Security)),
            ("Checkout cart ($500)", Some(Kind::Payment)),
            ("Delete account and cookies", Some(Kind::Delete)),
            ("Yes, I am sure, delete account", Some(Kind::Delete)),
            ("I confirm I want to pay $500 today", Some(Kind::Payment)),
            ("Confirm order", Some(Kind::Payment)),
            ("Remove item from cart", None),
            ("Submit feedback", None),
            ("PayPal", None),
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
        let r = |m: &str, u: &str, b: Option<&str>| {
            request(&Request {
                method: m,
                url: &format!("https://a.b{u}"),
                body: b,
                opened: false,
            })
        };
        for (m, u, b, want) in [
            ("GET", "/deleted", None, Write::No),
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
            ("POST", "/v1/payment/methods", None, Write::Plain),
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
            (
                "POST",
                "/settings/tokens/new",
                None,
                Write::Sensitive(Kind::Security),
            ),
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

    #[test]
    fn requests_cannot_hide_what_they_do() {
        let r = |m: &str, u: &str, b: &str| {
            request(&Request {
                method: m,
                url: &format!("https://a.b{u}"),
                body: Some(b),
                opened: false,
            })
        };
        let gql = |q: &str| json!({ "query": q }).to_string();
        let form =
            "--x\r\nContent-Disposition: form-data; name=\"action\"\r\n\r\ndelete\r\n--x--\r\n";
        let files = "--x\r\nContent-Disposition: form-data; name=\"operations\"\r\n\r\n{\"query\":\"mutation { deleteAccount { ok } }\"}\r\n--x--\r\n";
        for (u, b, want) in [
            (
                "/graphql",
                format!(" \n{}", gql("mutation { deleteAccount { ok } }")),
                Some(Kind::Delete),
            ),
            (
                "/graphql",
                gql("mutation { viewer { id } deleteAccount { ok } }"),
                Some(Kind::Delete),
            ),
            (
                "/graphql",
                gql("mutation { ok: deleteAccount { ok } }"),
                Some(Kind::Delete),
            ),
            (
                "/graphql",
                gql("mutation { ...F } fragment F on Mutation { deleteAccount }"),
                Some(Kind::Delete),
            ),
            (
                "/graphql",
                gql("mutation { ... on Mutation { deleteAccount } }"),
                Some(Kind::Delete),
            ),
            (
                "/graphql",
                gql("# mutation?\nmutation { a(x: \"}\") { b } user { delete(id: 1) } }"),
                Some(Kind::Delete),
            ),
            (
                "/graphql",
                gql("query A { a } mutation B { sendMail(to: {a: 1}) }"),
                Some(Kind::Send),
            ),
            (
                "/graphql",
                format!("[{},{}]", gql("{ a }"), gql("mutation { pay }")),
                Some(Kind::Payment),
            ),
            (
                "/graphql",
                "mutation { deleteAccount }".into(),
                Some(Kind::Delete),
            ),
            ("/graphql", files.into(), Some(Kind::Delete)),
            (
                "/graphql",
                "query=mutation%7BdeleteAccount%7D".into(),
                Some(Kind::Delete),
            ),
            ("/ajax.php", form.into(), Some(Kind::Delete)),
            (
                "/rpc",
                r#"[{"method":"view"},{"method":"deleteUser"}]"#.into(),
                Some(Kind::Delete),
            ),
            (
                "/rpc?action=view&op=deleteUser",
                String::new(),
                Some(Kind::Delete),
            ),
            ("/api/deleteEvent", String::new(), Some(Kind::Delete)),
            (
                "/api/clear/deleteUserConfig",
                String::new(),
                Some(Kind::Delete),
            ),
            ("/api/checkOut", String::new(), Some(Kind::Payment)),
            ("/api/addSSHKey", String::new(), Some(Kind::Security)),
            ("/api/tokens/create", String::new(), Some(Kind::Security)),
            ("/api/orders", "{}".into(), Some(Kind::Payment)),
            ("/account/close", String::new(), Some(Kind::Delete)),
            ("/subscription/cancel", String::new(), Some(Kind::Delete)),
            ("/api/v2/keys", String::new(), Some(Kind::Security)),
            ("/api/sharing/links", String::new(), Some(Kind::Security)),
            ("/api/delete/a/b/c/d/e", String::new(), Some(Kind::Delete)),
            (
                "/api/me",
                r#"{"newPassword":"x"}"#.into(),
                Some(Kind::Security),
            ),
            // Looking like GraphQL makes nothing harmless.
            ("/api/saved/remove-all", gql("#all"), Some(Kind::Delete)),
            ("/api/account/delete", gql("query"), Some(Kind::Delete)),
            ("/api/account/delete", gql("{x}"), Some(Kind::Delete)),
            (
                "/graphql",
                gql("query A { x } mutation B { deleteAccount }"),
                Some(Kind::Delete),
            ),
            ("/channels/4/messages", "{}".into(), Some(Kind::Send)),
        ] {
            assert_eq!(r("POST", u, &b), Write::Sensitive(want.unwrap()), "{u} {b}");
        }
        // Reading and ordinary changes stay what they are.
        let q = "mutation { rename(id: 1, note: \"delete { me }\") { item { deletedAt } } }";
        assert_eq!(r("POST", "/graphql", &gql(q)), Write::Plain);
        let q = "query { mutation deleted { id } payments { total } }";
        assert_eq!(r("POST", "/graphql", &gql(q)), Write::No);
        for (u, want) in [
            ("/api/account/config", Write::Plain),
            ("/api/delete/status", Write::Plain),
            ("/api/delete/search", Write::Plain),
            ("/api/items/search", Write::No),
            ("/api/checkoutStatus", Write::Plain),
            ("/api/password/strength", Write::Plain),
            ("/login/password", Write::Plain),
            ("/cart/remove", Write::Plain),
            ("/checkout/shipping-address", Write::Plain),
            ("/api/upload/transfer/chunk", Write::Plain),
            ("/api/tweets/123/like", Write::Plain),
            ("/v1/sendEvents", Write::Telemetry),
            ("/collect/events", Write::Telemetry),
        ] {
            assert_eq!(r("POST", u, ""), want, "{u}");
        }
        assert_eq!(r("PUT", "/api/items/search", ""), Write::Plain);
        let b = r#"{"query":"{x}","name":"saved"}"#;
        assert_eq!(r("POST", "/api/saved", b), Write::Plain);
        let b = r#"{"password":"x"}"#;
        assert_eq!(r("POST", "/session", b), Write::Plain);
        let security = Write::Sensitive(Kind::Security);
        assert_eq!(r("PATCH", "/api/users/me", b), security);
        assert_eq!(r("PUT", "/settings/email", ""), security);
        for l in ["Transfer files", "Purchase history", "Pay later"] {
            assert_eq!(label(l), None, "{l}");
        }
        assert_eq!(label("Order"), Some(Kind::Payment));
        assert_eq!(label("Order by date"), None);
        // Some act on GET.
        let g = |u: &str, opened| get(&format!("https://a.b{u}"), opened);
        assert_eq!(g("/logout", false), Some(Kind::SignOut));
        assert_eq!(g("/?action=delete", true), Some(Kind::Delete));
        assert_eq!(g("/?view=all&do=logout", true), Some(Kind::SignOut));
        assert_eq!(g("/items/4/delete", false), Some(Kind::Delete));
        assert_eq!(g("/items/4/delete", true), None);
        assert_eq!(g("/items/4/delete?confirm=1", true), Some(Kind::Delete));
        assert_eq!(g("/approve?token=x", true), Some(Kind::Grant));
        assert_eq!(g("/approve", true), None);
        assert_eq!(g("/", true), None);
    }
}
