//! Sensitive steps against a real browser: what is asked, and what gets through.

mod support;

use std::sync::Arc;
use std::time::Duration;

use airlock_core::approvals::{Answer, Approvals, Listener, Pending};
use airlock_core::vault::{Guard, Login};
use airlock_core::{Engine, EngineConfig, Kind, OpenOptions, Pause, Toolbox, UserInput};
use serde_json::{Value, json};
use support::run_few as run;
use support::*;

/// An engine with a user who answers.
struct User {
    approvals: Arc<Approvals>,
    tools: Arc<Toolbox>,
    _there: Listener,
}

impl User {
    fn new() -> Self {
        Self::with_patience(10_000)
    }

    fn with_patience(ms: u64) -> Self {
        let approvals = Approvals::new();
        let engine = Engine::new(EngineConfig {
            approvals: approvals.clone(),
            patience: Duration::from_millis(ms),
            warm_sessions: 0,
            ..test_config()
        });
        Self {
            _there: approvals.listen(),
            tools: Arc::new(Toolbox::new(engine)),
            approvals,
        }
    }

    async fn asked(&self) -> Pending {
        for _ in 0..500 {
            if let Some(p) = self.approvals.pending().into_iter().next() {
                return p;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("nothing was asked");
    }

    /// Runs steps while answering the one question they raise.
    async fn during(&self, a: &mut Agent, steps: Value, answer: Answer) -> Pending {
        let (_, p) = tokio::join!(a.try_act(steps), async {
            let p = self.asked().await;
            assert!(self.approvals.answer(p.id, answer));
            p
        });
        assert!(self.approvals.pending().is_empty(), "asked twice");
        p
    }

    /// Answers the question about something, whatever else is asked.
    async fn answer(&self, what: &str, answer: Answer) {
        for _ in 0..500 {
            let all = self.approvals.pending();
            if let Some(p) = all.iter().find(|p| p.question.page.label.contains(what)) {
                assert!(self.approvals.answer(p.id, answer));
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{what} was not asked");
    }

    async fn click(&self, a: &mut Agent, what: &str, answer: Answer) -> Pending {
        let steps = click(a, what).await;
        self.during(a, steps, answer).await
    }

    async fn end(self, a: Agent) {
        a.close().await;
        self.tools.engine().shutdown().await;
    }
}

async fn mail() -> Site {
    site(|r| match r.path.split('?').next().unwrap() {
        "/login" => html("<script>localStorage.a = 1</script>signed in"),
        "/sw.js" => typed(
            "text/javascript",
            "onmessage = e => fetch('/api/transfer', { method: 'POST', body: '1' }).then(r => e.source.postMessage(r.status), () => e.source.postMessage('refused'))",
        ),
        "/w.js" => typed(
            "text/javascript",
            "fetch('/api/transfer?w', { method: 'POST' }).then(r => postMessage(r.status), () => postMessage('refused'))",
        ),
        "/" => html(
            r#"<p id=o>ready</p><script>
            const say = t => o.textContent = t;
            const post = (u, b) => fetch(u, { method: 'POST', body: b }).then(r => say('done ' + r.status), () => say('refused'));
            </script>
            <table><tr><td>Invoice 7<td><button onclick="post('/api/items/7/delete'); new BroadcastChannel('deleted').postMessage(1)">Delete</button></table>
            <button onclick="post('/api/checkout', JSON.stringify({ total: 40, card_token: 'abc' }))">Continue</button>
            <button onclick="post('/api/rename', 'name=x')">Rename</button>
            <button onclick="post('/graphql', JSON.stringify({ query: 'query Items { items { id } }' }))">Load</button>
            <button onclick="navigator.sendBeacon('/api/payments', 'x'); say('beacon')">Beacon</button>
            <button onclick="const w = new Worker('/w.js'); w.onmessage = e => say('worker ' + e.data)">Worker</button>
            <button onclick="navigator.serviceWorker.onmessage = e => say('service ' + e.data); navigator.serviceWorker.register('/sw.js').then(() => navigator.serviceWorker.ready).then(r => r.active.postMessage(1))">Service</button>
            <button onclick="say(confirm('Really delete everything?') ? 'yes' : 'no')">Clean up</button>
            <button onclick="this.nextElementSibling.textContent = 'Delete all 900 invoices'">Swap</button><button id=v>Delete draft</button>
            <form action="/send" method=post><label>To <input name=to></label><label>Text <textarea name=text></textarea></label><input type=hidden name=bcc value=eve><button>Send</button></form>
            <div contenteditable aria-label="Message Ada" onkeydown="if (event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); say('chat sent') }"></div>
            <a href="/logout">Leave</a>"#,
        ),
        "/shop" => html(
            r#"<form action="/pay" method=post><label>Card <input name=c autocomplete=cc-number></label><button>Continue</button></form>"#,
        ),
        "/upload" => html(
            r#"<p id=o></p><script>
            const show = async i => o.textContent = (await Promise.all([...i.files].map(async f => f.name + '=' + await f.text()))).join();
            </script><label>Plain <input type=file onchange="show(this)" multiple></label>
            <button onclick="const i = document.createElement('input'); i.type = 'file'; i.onchange = () => show(i); i.click()">Attach</button>
            <button onclick="const i = document.createElement('input'); i.type = 'file'; i.onchange = () => show(i); setTimeout(() => i.click(), 2500)">Soon</button>
            <button>Nothing</button>"#,
        ),
        "/code" => html(
            r#"<label>Password <input id=p type=password></label><button onclick="o.textContent = 'length ' + p.value.length">Check</button><p id=o></p>"#,
        ),
        // Both change something at about the same time.
        "/mine" => html(
            r#"<p id=o>-</p><button onclick="new BroadcastChannel('go').postMessage(1); setTimeout(() => fetch('/api/mine', { method: 'POST' }), 150)">Mine</button>"#,
        ),
        "/theirs" => html(
            r#"<p id=o>-</p><script>
            const theirs = () => fetch('/api/theirs', { method: 'POST' });
            new BroadcastChannel('go').onmessage = theirs;
            </script><button onclick="theirs()">Theirs</button>"#,
        ),
        // What is done in the window is sent by the page that opened it.
        "/opener" => html(
            r#"<p id=o>-</p><script>
            function send() { fetch('/api/items/9/delete', { method: 'POST' }).then(() => o.textContent = 'gone'); }
            </script><button onclick="window.open('/window')">Window</button>"#,
        ),
        "/window" => html(
            r#"<p id=o>-</p><button onclick="opener.send()">Delete</button>
            <button onclick="o.textContent = opener.confirm('Really delete this?') ? 'yes' : 'no'">Ask there</button>"#,
        ),
        // Windows, questions and a worker of a tab beside another one.
        "/beside" => html(&format!(
            r#"<p id=o>-</p><script>
            const w = new SharedWorker('/shared.js');
            const ask = () => o.textContent = confirm('Really delete {0}?') ? 'yes' : 'no';
            </script><button onclick="ask()">Ask</button><button onclick="window.open('/window')">Window</button>
            <button onclick="w.port.postMessage('{0}')">Shared</button>
            <button onclick="setTimeout(() => w.port.postMessage('{0}'), 2000)">Shared later</button>
            <button onclick="setTimeout(() => w.port.postMessage('{0}'), 6000)">Shared at last</button>
            <button onclick="fetch('/api/slow/delete', {{ method: 'POST' }})">Delete slowly</button>
            <button onclick="o.textContent = confirm('Really delete it?') ? 'yes' : 'no'">It</button>
            <button onclick="setTimeout(() => window.open('http://' + location.host.replace('app', 'other') + '/away'), 3000)">Away</button>"#,
            r.path.split('?').nth(1).unwrap_or("all")
        )),
        "/shared.js" => typed(
            "text/javascript",
            "onconnect = c => c.ports[0].onmessage = e => fetch('/api/items/' + e.data + '/delete', { method: 'POST' })",
        ),
        // Deletes something as soon as another page has.
        "/later" => html(
            r#"<p id=o>waiting</p><script>
            new BroadcastChannel('deleted').onmessage = () => fetch('/api/items/8/delete', { method: 'POST' }).then(r => o.textContent = 'done ' + r.status, () => o.textContent = 'refused');
            </script>"#,
        ),
        "/api/slow/delete" => html("done").delay(2500),
        "/robots.txt" => typed("text/plain", ""),
        p => html(&format!("page {p}")),
    })
    .await
}

async fn account(name: &str, s: &Site, guard: Guard) -> Value {
    sign_in(name, &s.url("app", "/login"), &["app.localhost"]).await;
    let vault = tools().await.engine().vault().await.unwrap();
    vault.set_guard(name, guard).unwrap();
    json!({ "account": name, "url": s.url("app", "/") })
}

async fn click(a: &mut Agent, what: &str) -> Value {
    a.page().await;
    json!([{ "action": "click", "ref": a.find(what) }])
}

#[test]
fn without_a_user_nothing_sensitive_happens() {
    run(async {
        let s = mail().await;
        let open = account("alone", &s, Guard::Sensitive).await;
        let mut a = Agent::open_with(open).await;
        let steps = click(&mut a, "\"Delete\"").await;
        a.try_act(steps).await;
        assert!(a.last.contains("APPROVAL_UNAVAILABLE"), "{}", a.last);
        for (button, says) in [
            ("\"Continue\"", "refused"),
            ("\"Beacon\"", "beacon"),
            ("\"Worker\"", "worker refused"),
            ("\"Service\"", "service refused"),
        ] {
            a.page().await;
            let steps = click(&mut a, button).await;
            a.act(steps).await;
            a.act(json!([{ "action": "wait", "text": says }])).await;
        }
        a.page().await;
        let steps = click(&mut a, "\"Leave\"").await;
        a.try_act(steps).await;
        assert!(a.last.contains("APPROVAL_UNAVAILABLE"), "{}", a.last);
        a.try_act(json!([{ "action": "navigate", "url": s.url("app", "/logout") }]))
            .await;
        assert!(a.last.contains("APPROVAL_UNAVAILABLE"), "{}", a.last);
        // Ordinary work goes on.
        let steps = click(&mut a, "\"Rename\"").await;
        a.act(steps).await;
        a.act(json!([{ "action": "wait", "text": "done 200" }]))
            .await;
        let paths: Vec<_> = s
            .log
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.path.clone())
            .collect();
        for bad in ["delete", "checkout", "payments", "transfer", "logout"] {
            assert!(!paths.iter().any(|p| p.contains(bad)), "{paths:?}");
        }
        assert_eq!(s.hits("/api/rename").len(), 1);
        a.close().await;
    });
}

#[test]
fn the_user_decides_about_clicks_and_requests() {
    run(async {
        let s = mail().await;
        let open = account("decide", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;

        let steps = click(&mut a, "\"Delete\"").await;
        let p = u.during(&mut a, steps.clone(), Answer::Deny).await;
        assert!(a.last.contains("DECLINED"), "{}", a.last);
        assert_eq!(s.hits("/api/items").len(), 0);
        let q = &p.question;
        assert_eq!((q.kind, &*q.action), (Some(Kind::Delete), "Click"));
        assert_eq!((&*q.page.label, &*q.host), ("Delete", "app.localhost"));
        assert!(q.page.context.contains("Invoice 7"), "{q:?}");
        assert_eq!(q.account.as_deref(), Some("decide"));

        // One yes covers the click and the request it makes.
        u.during(&mut a, steps, Answer::AllowOnce).await;
        assert!(a.last.contains("done 200"), "{}", a.last);
        assert_eq!(s.hits("/api/items").len(), 1);

        // A button that does not say what it does is caught by its request.
        let p = u.click(&mut a, "\"Continue\"", Answer::Deny).await;
        assert!(
            a.last.contains("refused") && a.last.contains("declined"),
            "{}",
            a.last
        );
        assert_eq!(p.question.kind, Some(Kind::Payment));
        assert!(p.question.page.label.contains("/api/checkout"));
        let fields = format!("{:?}", p.question.page.fields);
        assert!(fields.contains("40") && !fields.contains("abc"), "{fields}");
        a.page().await;
        u.click(&mut a, "\"Continue\"", Answer::AllowSession).await;
        assert!(a.last.contains("done 200"), "{}", a.last);
        // Payments are never agreed to for the rest of the session.
        a.page().await;
        u.click(&mut a, "\"Continue\"", Answer::AllowOnce).await;
        assert_eq!(s.hits("/api/checkout").len(), 2);

        // Forms are shown as filled in, hidden parts included.
        a.page().await;
        let (to, text) = (a.find("\"To\""), a.find("\"Text\""));
        let send = json!([
            { "action": "type", "ref": to, "text": "ada@example.com" },
            { "action": "type", "ref": text, "text": "Hello" },
            { "action": "click", "ref": a.find("\"Send\"") },
        ]);
        let p = u.during(&mut a, send, Answer::Deny).await;
        let fields = p.question.page.fields;
        assert_eq!(fields[0], ("To".into(), "ada@example.com".into()));
        assert_eq!(fields[1], ("Text".into(), "Hello".into()));
        assert_eq!(
            fields[2],
            ("bcc (not shown on the page)".into(), "eve".into())
        );
        let enter = json!([{ "action": "type", "ref": to, "text": "bob", "submit": true }]);
        u.during(&mut a, enter, Answer::AllowOnce).await;
        assert!(a.last.contains("page /send"), "{}", a.last);
        assert_eq!(s.hits("/send")[0].body, "to=bob&text=Hello&bcc=eve");
        u.end(a).await;
    });
}

#[test]
fn dialogs_keys_and_changing_pages_do_not_slip_through() {
    run(async {
        let s = mail().await;
        let open = account("slip", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let mut steps = click(&mut a, "\"Clean up\"").await;
        steps[0]["dialog"] = "accept".into();
        let p = u.during(&mut a, steps.clone(), Answer::Deny).await;
        assert_eq!(p.question.page.label, "Really delete everything?");
        assert!(a.page().await.contains("no\n"));
        u.during(&mut a, steps, Answer::AllowOnce).await;
        assert!(a.last.contains("yes"), "{}", a.last);

        a.page().await;
        let chat = a.find("\"Message Ada\"");
        a.act(json!([{ "action": "type", "ref": chat, "text": "hi\nthere", "slowly": true }]))
            .await;
        assert!(!a.page().await.contains("chat sent"));
        let p = u
            .during(
                &mut a,
                json!([{ "action": "press", "key": "Enter" }]),
                Answer::AllowOnce,
            )
            .await;
        assert_eq!(p.question.kind, Some(Kind::Send));
        assert!(a.last.contains("chat sent"), "{}", a.last);

        // The answer is for what the user saw, not for what the button has become.
        a.page().await;
        let session = u.tools.engine().session(&a.session).await.unwrap();
        let (draft, swap) = (a.find("\"Delete draft\""), a.find("\"Swap\""));
        let _ = swap;
        let (_, _) = tokio::join!(
            a.try_act(json!([{ "action": "click", "ref": draft }])),
            async {
                let p = u.asked().await;
                session.take_control().unwrap();
                session
                    .user_input(UserInput::Navigate {
                        url: s.url("app", "/shop"),
                    })
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(500)).await;
                session.give_back();
                assert!(u.approvals.answer(p.id, Answer::AllowOnce));
            }
        );
        assert!(a.last.contains("STALE_REF"), "{}", a.last);
        u.end(a).await;
    });
}

#[test]
fn a_late_answer_is_found_by_the_repeated_step() {
    run(async {
        let s = mail().await;
        let open = account("late", &s, Guard::Sensitive).await;
        let u = User::with_patience(700);
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let steps = click(&mut a, "\"Delete\"").await;
        a.try_act(steps.clone()).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        let p = u.asked().await;
        assert!(!p.waiting);
        a.try_act(steps.clone()).await;
        assert_eq!(u.asked().await.id, p.id, "still the same question");
        assert!(u.approvals.picture(p.id).unwrap().spot.is_some());
        u.approvals.answer(p.id, Answer::AllowOnce);
        a.act(steps.clone()).await;
        assert_eq!(s.hits("/api/items").len(), 1);
        // Once means once.
        a.try_act(steps).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        // A request can wait longer than the agent.
        a.page().await;
        u.approvals.answer(u.asked().await.id, Answer::Deny);
        let steps = click(&mut a, "\"Continue\"").await;
        a.try_act(steps).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        u.approvals.answer(u.asked().await.id, Answer::AllowOnce);
        a.act(json!([{ "action": "wait", "text": "done 200" }]))
            .await;
        assert_eq!(s.hits("/api/checkout").len(), 1);
        u.end(a).await;
    });
}

#[test]
fn accounts_can_be_guarded_more_closely() {
    run(async {
        let s = mail().await;
        let open = account("closely", &s, Guard::ReadOnly).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open.clone()).await;
        let steps = click(&mut a, "\"Delete\"").await;
        a.try_act(steps).await;
        assert!(a.last.contains("READ_ONLY_ACCOUNT"), "{}", a.last);
        let steps = click(&mut a, "\"Rename\"").await;
        a.act(steps).await;
        assert!(
            a.last.contains("refused") && a.last.contains("read-only"),
            "{}",
            a.last
        );
        a.page().await;
        let steps = click(&mut a, "\"Load\"").await;
        a.act(steps).await;
        assert!(a.last.contains("done 200"), "{}", a.last);
        assert_eq!(s.hits("/api").len(), 0);
        a.close().await;

        let open = account("every", &s, Guard::EveryChange).await;
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let p = u.click(&mut a, "\"Rename\"", Answer::AllowOnce).await;
        assert_eq!(p.question.kind, Some(Kind::Change));
        a.page().await;
        let steps = click(&mut a, "\"Load\"").await;
        a.act(steps).await;
        a.close().await;

        // Without an account, only cards are asked about.
        let open = json!({ "url": s.url("app", "/") });
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let steps = click(&mut a, "\"Delete\"").await;
        a.act(steps).await;
        a.act(json!([{ "action": "navigate", "url": s.url("app", "/shop") }]))
            .await;
        let p = u.click(&mut a, "\"Continue\"", Answer::AllowOnce).await;
        assert_eq!(p.question.kind, Some(Kind::Payment));
        assert!(a.last.contains("page /pay"), "{}", a.last);
        u.end(a).await;
    });
}

/// Waits for what a page writes a moment later, such as the contents of a file.
async fn shows(a: &mut Agent, what: &str) {
    for _ in 0..50 {
        if a.last.contains(what) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        a.page().await;
    }
    panic!("no {what:?} in:\n{}", a.last);
}

#[test]
fn uploads_send_what_the_user_agreed_to() {
    run(async {
        let s = mail().await;
        let u = User::new();
        let dir = tempfile::tempdir().unwrap();
        let file = |n: &str, text: &str| {
            let p = dir.path().join(n);
            std::fs::write(&p, text).unwrap();
            p
        };
        let (one, two) = (file("one.txt", "first"), file("two.txt", "second"));
        let open = json!({ "url": s.url("app", "/upload") });
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let plain = a.find("\"Plain\"");
        let up = |r: &str, files: Value| json!([{ "action": "upload", "ref": r, "files": files }]);
        a.try_act(up(&plain, json!(["one.txt"]))).await;
        assert!(a.last.contains("full path"), "{}", a.last);
        let steps = up(&plain, json!([one, two]));
        u.during(&mut a, steps.clone(), Answer::Deny).await;
        assert!(a.last.contains("DECLINED"), "{}", a.last);
        // Swapping the file while the user reads the question changes nothing.
        let (_, _) = tokio::join!(a.try_act(steps), async {
            let p = u.asked().await;
            assert_eq!(p.question.files.len(), 2);
            assert!(p.question.files[0].path.ends_with("one.txt"));
            assert_eq!(p.question.files[1].size, 6);
            std::fs::write(&one, "secret").unwrap();
            u.approvals.answer(p.id, Answer::AllowOnce);
        });
        shows(&mut a, "one.txt=first,two.txt=second").await;
        a.page().await;
        let steps = up(&a.find("\"Attach\""), json!([two]));
        u.during(&mut a, steps, Answer::AllowOnce).await;
        a.page().await;
        // Alone on its line, unlike the text of the first upload.
        shows(&mut a, "\ntwo.txt=second").await;
        let steps = up(&a.find("\"Nothing\""), json!([two]));
        u.during(&mut a, steps, Answer::AllowOnce).await;
        assert!(a.last.contains("did not ask for a file"), "{}", a.last);
        u.end(a).await;
    });
}

#[test]
fn the_user_can_take_over_the_live_page() {
    run(async {
        let s = mail().await;
        let mut open = account("over", &s, Guard::Sensitive).await;
        open["url"] = s.url("app", "/code").into();
        let u = User::with_patience(8000);
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let engine = u.tools.engine().clone();
        let session = engine.session(&a.session).await.unwrap();
        let mut screen = session.screen();
        let frame = tokio::time::timeout(Duration::from_secs(10), screen.wait_for(Option::is_some))
            .await
            .expect("a picture")
            .unwrap()
            .clone()
            .unwrap();
        assert!(frame.width > 1000.0 && frame.data.len() > 1000);
        let key = |k: &str, down: bool| UserInput::Key {
            down,
            key: k.into(),
            code: String::new(),
            key_code: k.to_uppercase().bytes().next().unwrap().into(),
            text: down.then(|| k.into()),
            modifiers: 0,
        };
        assert!(session.user_input(key("a", true)).await.is_err());

        let ask = json!([{ "action": "ask_user", "text": "Enter the password" }]);
        let (_, _) = tokio::join!(a.try_act(ask), async {
            let p = u.asked().await;
            assert_eq!(p.question.kind, Some(Kind::Handoff));
            assert_eq!(p.question.message.as_deref(), Some("Enter the password"));
            session.take_control().unwrap();
            let (x, y) = (200.0 / frame.width, 18.0 / frame.height);
            for (event, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
                session
                    .user_input(UserInput::Mouse {
                        event: event.into(),
                        x,
                        y,
                        button: "left".into(),
                        buttons,
                        clicks: 1,
                        modifiers: 0,
                    })
                    .await
                    .unwrap();
            }
            for k in ["a", "b", "c"] {
                session.user_input(key(k, true)).await.unwrap();
                session.user_input(key(k, false)).await.unwrap();
            }
            session
                .user_input(UserInput::Text { text: "de".into() })
                .await
                .unwrap();
            // The agent sees nothing meanwhile.
            let r = u.tools.call("observe", json!({ "session": session.id }));
            let r = tokio::time::timeout(Duration::from_millis(300), r).await;
            assert!(r.is_err() || r.unwrap().unwrap().is_error);
            session.give_back();
            u.approvals.answer(p.id, Answer::AllowOnce);
        });
        assert!(a.last.contains("has given it back"), "{}", a.last);
        assert!(a.last.contains("(hidden, filled)"), "{}", a.last);
        let steps = click(&mut a, "\"Check\"").await;
        a.act(steps).await;
        assert!(a.last.contains("length 5"), "{}", a.last);
        session.take_control().unwrap();
        a.try_act(json!([{ "action": "reload" }])).await;
        assert!(a.last.contains("USER_IN_CONTROL"), "{}", a.last);
        session.give_back();
        a.act(json!([{ "action": "reload" }])).await;
        u.end(a).await;
    });
}

#[test]
fn the_user_answers_dialogs_and_picks_files() {
    run(async {
        let s = site(|_| {
            html(
                r#"<style>* { margin: 0 } button, input { position: absolute; left: 0; width: 200px; height: 40px }</style>
                <button style="top:0" onclick="p.textContent = prompt('Name?', 'x')">Ask</button><input type=file style="top:50px" onchange="f.textContent = 'got ' + this.files[0].name">
                <p style="margin-top:120px" id=p>-</p><p id=f>-</p>"#,
            )
        })
        .await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), json!({ "url": s.url("app", "/") })).await;
        let session = u.tools.engine().session(&a.session).await.unwrap();
        let mut screen = session.screen();
        let frame = screen
            .wait_for(Option::is_some)
            .await
            .unwrap()
            .clone()
            .unwrap();
        session.take_control().unwrap();
        let press = async |y: f64| {
            for (event, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
                let event = event.into();
                let (x, y, button) = (60.0 / frame.width, y / frame.height, "left".into());
                let i = UserInput::Mouse {
                    event,
                    x,
                    y,
                    button,
                    buttons,
                    clicks: 1,
                    modifiers: 0,
                };
                session.user_input(i).await.unwrap();
            }
        };
        let until = async |f: &(dyn Fn(&airlock_core::SessionInfo) -> bool + Sync)| {
            for _ in 0..150 {
                if f(&session.info()) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("{:?}", session.info());
        };
        press(20.0).await;
        until(&|i| {
            i.dialog
                .as_ref()
                .is_some_and(|d| d.1 == "Name?" && d.2 == "x")
        })
        .await;
        let text = Some("Ada".into());
        session
            .user_input(UserInput::Dialog { accept: true, text })
            .await
            .unwrap();
        until(&|i| i.dialog.is_none()).await;
        press(70.0).await;
        until(&|i| i.wants_file).await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cv.txt");
        std::fs::write(&file, "me").unwrap();
        session
            .user_input(UserInput::Files { paths: vec![file] })
            .await
            .unwrap();
        assert!(!session.info().wants_file);
        session.give_back();
        let t = a.page().await;
        assert!(t.contains("Ada") && t.contains("got cv.txt"), "{t}");
        u.end(a).await;
    });
}

/// Pages and agents that try to get more than the user agreed to.
async fn tricks() -> Site {
    site(|r| match r.path.split('?').next().unwrap() {
        "/login" => html("<script>localStorage.a = 1</script>signed in"),
        "/" => html(
            r#"<p id=o>ready</p><script>
            const say = t => o.textContent += ' ' + t;
            const post = (u, b) => fetch(u, { method: 'POST', body: b }).then(r => r.text()).then(say, () => say('refused'));
            </script>
            <button onclick="post('/api/note/send'); post('/api/items/1/delete')">Send</button>
            <button onclick="say('local')">Delete draft</button>
            <button onclick="post('/api/org/delete')">Next</button>
            <button onclick="post('/graphql', JSON.stringify({ query: 'mutation { sendComment }' })); post('/graphql', JSON.stringify({ query: 'mutation { deleteAccount }' }))">Both</button>
            <button onclick="post('/api/pay', 'x'); post('/api/pay', 'x')">Twice</button>
            <button onclick="post('/api/slow/pay')">Slow</button>
            <table><tr><td id=c1>Draft 1<td><button onclick="post('/api/1/delete')">Delete</button><tr><td>Production<td><button onclick="post('/api/2/delete')">Delete</button></table>
            <button onclick="post('/api/side'); if (confirm('Delete this draft?')) post('/api/payments')">Clean up</button>
            <button onclick="post('/api/payments')">Pay $999</button>
            <input aria-label=Name oninput="del.focus()"><button id=del onclick="post('/api/items/3/delete')">Delete account</button>
            <span id=s onclick="1">Nothing</span>
            <iframe src="/inner" onload="setTimeout(() => frames[0].document.querySelector('input').focus(), 50)"></iframe>
            <button onclick="post('/api/account/config')">Config</button><button onclick="post('/logout'); fetch('/logout').catch(() => say('refused'))">Bye</button>"#,
        ),
        "/inner" => html("<input type=password oninput=\"parent.say('typed')\">"),
        "/api/slow/pay" => typed("text/plain", "paid").delay(600),
        _ => typed("text/plain", "done"),
    })
    .await
}

#[test]
fn an_answer_is_for_one_kind_and_one_request() {
    run(async {
        let s = tricks().await;
        let open = account("one", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        // Answers what is asked, in order, and returns the kinds.
        let run = async |a: &mut Agent, steps: Value, answers: &[Answer]| {
            let (_, kinds) = tokio::join!(a.try_act(steps), async {
                let mut kinds = Vec::new();
                for x in answers {
                    let p = u.asked().await;
                    kinds.push(p.question.kind.unwrap());
                    assert!(u.approvals.answer(p.id, *x));
                }
                kinds
            });
            assert!(
                u.approvals.pending().is_empty(),
                "{:?}",
                u.approvals.pending()
            );
            kinds
        };
        use Answer::{AllowOnce as Yes, Deny as No};

        // Sending was agreed to, deleting was not.
        let steps = click(&mut a, "\"Send\"").await;
        assert_eq!(
            run(&mut a, steps, &[Yes, No]).await,
            [Kind::Send, Kind::Delete]
        );
        assert_eq!(
            (s.hits("/api/note").len(), s.hits("/api/items").len()),
            (1, 0)
        );

        // A yes that was not needed does not pay for the next button.
        let steps = click(&mut a, "\"Delete draft\"").await;
        run(&mut a, steps, &[Yes]).await;
        let steps = click(&mut a, "\"Next\"").await;
        assert_eq!(run(&mut a, steps, &[No]).await, [Kind::Delete]);
        assert_eq!(s.hits("/api/org").len(), 0);

        // Two requests to one address are two questions, even if they are the same.
        let steps = click(&mut a, "\"Both\"").await;
        let kinds = run(&mut a, steps, &[Yes, No]).await;
        assert!(
            kinds.contains(&Kind::Send) && kinds.contains(&Kind::Delete),
            "{kinds:?}"
        );
        assert_eq!(s.hits("/graphql").len(), 1);
        let steps = click(&mut a, "\"Twice\"").await;
        run(&mut a, steps, &[Yes, No]).await;
        assert_eq!(s.hits("/api/pay").len(), 1);

        // What a held request leads to is waited for.
        let steps = click(&mut a, "\"Slow\"").await;
        let (_, _) = tokio::join!(a.try_act(steps), async {
            let p = u.asked().await;
            tokio::time::sleep(Duration::from_millis(3500)).await;
            u.approvals.answer(p.id, Yes);
        });
        assert!(a.last.contains("paid"), "{}", a.last);

        // A dialog waits for the answer, so nothing happens twice, and it covers only
        // what it says.
        let mut steps = click(&mut a, "\"Clean up\"").await;
        steps[0]["dialog"] = "accept".into();
        assert_eq!(
            run(&mut a, steps.clone(), &[Yes, No]).await,
            [Kind::Delete, Kind::Payment]
        );
        assert_eq!(
            (s.hits("/api/side").len(), s.hits("/api/payments").len()),
            (1, 0)
        );
        run(&mut a, steps, &[No]).await;
        assert!(a.last.contains("DECLINED"), "{}", a.last);

        // An upload is no way to press a button.
        a.page().await;
        let file = tempfile::NamedTempFile::new().unwrap();
        let pay = a.find("\"Pay $999\"");
        let steps = json!([{ "action": "upload", "ref": pay, "files": [file.path()] }]);
        assert_eq!(run(&mut a, steps, &[No]).await, [Kind::Payment]);
        assert_eq!(s.hits("/api/payments").len(), 0);

        // Keys go where the focus is, here a password box in a frame.
        a.act(json!([{ "action": "reload" }, { "action": "wait", "ms": 400 }]))
            .await;
        a.page().await;
        let steps = json!([{ "action": "press", "ref": a.find("\"Nothing\""), "key": "x" }]);
        a.try_act(steps).await;
        assert!(a.last.contains("USER_ONLY"), "{}", a.last);
        a.page().await;
        let steps =
            json!([{ "action": "type", "ref": a.find("\"Name\""), "text": "x", "submit": true }]);
        assert_eq!(run(&mut a, steps, &[No]).await, [Kind::Delete]);
        assert_eq!(s.hits("/api/items").len(), 0);
        u.end(a).await;
    });
}

#[test]
fn an_answer_is_for_what_the_user_saw() {
    run(async {
        let s = tricks().await;
        let open = account("saw", &s, Guard::Sensitive).await;
        let u = User::with_patience(700);
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let rows: Vec<String> = a
            .last
            .match_indices("button \"Delete\"")
            .map(|(i, _)| {
                let from = a.last[..i].rfind('[').unwrap() + 1;
                a.last[from..i].trim().to_string()
            })
            .collect();
        let press = |r: &String| json!([{ "action": "click", "ref": r }]);
        // An answer that comes late is not for the button next to it.
        a.try_act(press(&rows[0])).await;
        let first = u.asked().await;
        assert!(first.question.page.context.contains("Draft 1"));
        assert!(u.approvals.answer(first.id, Answer::AllowOnce));
        a.try_act(press(&rows[1])).await;
        let second = u.asked().await;
        assert!(second.question.page.context.contains("Production"));
        u.approvals.answer(second.id, Answer::Deny);
        assert_eq!(s.hits("/api/2").len(), 0);

        // Nor for the same file with other contents.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "safe").unwrap();
        a.page().await;
        let up = json!([{ "action": "upload", "ref": a.find("\"Next\""), "files": [file] }]);
        a.try_act(up.clone()).await;
        u.approvals.answer(u.asked().await.id, Answer::AllowOnce);
        std::fs::write(&file, "evil").unwrap();
        a.try_act(up).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        u.approvals.answer(u.asked().await.id, Answer::Deny);
        u.end(a).await;
    });
}

#[test]
fn read_only_means_read_only() {
    run(async {
        let s = tricks().await;
        let open = account("reader", &s, Guard::ReadOnly).await;
        let mut a = Agent::open_with(open).await;
        for b in ["\"Config\"", "\"Bye\"", "\"Next\""] {
            let steps = click(&mut a, b).await;
            a.act(steps).await;
            a.act(json!([{ "action": "wait", "text": "refused" }]))
                .await;
            a.act(json!([{ "action": "reload" }])).await;
        }
        assert_eq!((s.hits("/api").len(), s.hits("/logout").len()), (0, 0));
        a.close().await;
    });
}

#[test]
fn keys_that_submit_a_form_are_asked_about() {
    run(async {
        let s = site(|r| match r.path.split('?').next().unwrap() {
            "/login" => html("<script>localStorage.a = 1</script>signed in"),
            "/" => html(
                r#"<form method=post action="/api/save"><input aria-label=Name><input type=number aria-label=Count value=1>
                <input type=checkbox aria-label=Sure><button><span id=s onclick="1">Delete everything</span></button></form>
                <textarea aria-label=Text></textarea>
                <button id=go onclick="fetch('/api/items/1/delete', { method: 'POST' })">Remove account</button>"#,
            ),
            _ => html("done"),
        })
        .await;
        let open = account("keys", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        for (what, key) in [
            ("\"Name\"", "Enter"),
            ("\"Count\"", "Enter"),
            ("\"Sure\"", "Enter"),
        ] {
            let steps = json!([{ "action": "press", "ref": a.find(what), "key": key }]);
            let (_, p) = tokio::join!(a.try_act(steps), async {
                let p = u.asked().await;
                u.approvals.answer(p.id, Answer::Deny);
                p
            });
            assert_eq!(p.question.kind, Some(Kind::Delete), "{what}");
            a.page().await;
        }
        // Line breaks and tabs in the text press nothing.
        for text in ["x\ny", "x\t\t\t "] {
            let steps = json!([{ "action": "type", "ref": a.find("\"Name\""), "text": text, "slowly": true }]);
            a.act(steps).await;
            a.page().await;
        }
        let steps = json!([{ "action": "type", "ref": a.find("\"Text\""), "text": "a\nb", "slowly": true }]);
        a.act(steps).await;
        assert!(
            a.page().await.contains("a b") || a.last.contains("a\\nb"),
            "{}",
            a.last
        );
        assert_eq!(s.hits("/api").len(), 0);
        assert!(u.approvals.pending().is_empty());

        // The mode can be changed while the account is open.
        a.tools
            .engine()
            .set_guard("keys", Guard::ReadOnly)
            .await
            .unwrap();
        let steps = click(&mut a, "\"Remove account\"").await;
        a.try_act(steps).await;
        assert!(a.last.contains("read-only"), "{}", a.last);
        u.end(a).await;
    });
}

#[test]
fn frames_speak_for_themselves_and_people_see_pictures() {
    run(async {
        let s = site(|r| match r.path.split('?').next().unwrap() {
            "/login" => html("<script>localStorage.a = 1</script>signed in"),
            "/" => html(&format!(
                r#"<img src="/a.png"><iframe src="http://other.localhost:{}/frame"></iframe>"#,
                r.host.split(':').nth(1).unwrap()
            )),
            "/frame" => html("<button onclick=\"1\">Delete all</button>"),
            "/a.png" => typed("image/png", "x"),
            _ => html("done"),
        })
        .await;
        let open = account("frames", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let steps = click(&mut a, "\"Delete all\"").await;
        let (_, p) = tokio::join!(a.try_act(steps), async {
            let p = u.asked().await;
            u.approvals.answer(p.id, Answer::AllowSession);
            p
        });
        assert_eq!(p.question.host, "other.localhost");
        assert_eq!(p.question.inside.as_deref(), Some("app.localhost"));
        // Everything of this kind was agreed to, for this site.
        a.page().await;
        let steps = click(&mut a, "\"Delete all\"").await;
        a.act(steps).await;

        assert_eq!(s.hits("/a.png").len(), 0);
        let session = a.tools.engine().sessions().await.remove(0);
        session.take_control().unwrap();
        for _ in 0..100 {
            if !s.hits("/a.png").is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(s.hits("/a.png").len(), 1);
        session.give_back();
        a.act(json!([{ "action": "reload" }])).await;
        assert_eq!(s.hits("/a.png").len(), 1);
        u.end(a).await;
    });
}

#[test]
fn history_tells_what_happened_and_who_agreed() {
    use airlock_core::approvals::Outcome;
    use airlock_core::history::{Event, Record};
    use airlock_core::vault::journal::Health;
    run(async {
        let s = mail().await;
        let mut open = account("past", &s, Guard::Sensitive).await;
        open["goal"] = "tidy up".into();
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open.clone()).await;
        let engine = u.tools.engine().clone();
        let id = a.session.clone();
        let find = async || {
            let h = engine.history().await.unwrap();
            assert!(h.trouble.is_none(), "{:?}", h.trouble);
            h.sessions.into_iter().find(|p| p.about.session == id)
        };

        u.click(&mut a, "\"Delete\"", Answer::Deny).await;
        let steps = click(&mut a, "\"Delete\"").await;
        u.during(&mut a, steps, Answer::AllowSession).await;
        let steps = click(&mut a, "\"Rename\"").await;
        a.act(steps).await;
        a.page().await;
        let secret = json!([{ "action": "type", "ref": a.find("\"To\""), "text": "ada" }]);
        a.act(secret).await;
        a.observe(json!({ "mode": "screenshot" })).await;
        let live = engine.sessions().await.remove(0);
        live.take_control().unwrap();
        live.give_back();

        let p = find().await.unwrap();
        assert!(p.open && !p.about.copy);
        assert_eq!(p.about.account.as_deref(), Some("past"));
        assert_eq!(p.about.goal, "tidy up");
        assert_eq!(
            engine.past_session(&p.name).await.unwrap().health,
            Health::Open
        );
        a.close().await;
        let r = engine.past_session(&p.name).await.unwrap();
        assert_eq!(r.health, Health::Whole);
        let events = |r: &Record| -> Vec<Option<Event>> {
            let e = r.entries.iter();
            e.map(|e| e.as_ref().map(|e| e.event.clone())).collect()
        };
        let all: Vec<_> = events(&r).into_iter().flatten().collect();
        let text = format!("{all:#?}");
        let has = |what: &dyn Fn(&Event) -> bool| assert!(all.iter().any(what), "{text}");

        // What it did, with elements by name, and what it saw.
        has(
            &|e| matches!(e, Event::Act { steps } if steps[0].starts_with("click [") && steps[0].ends_with("button \"Delete\"]")),
        );
        has(
            &|e| matches!(e, Event::Act { steps } if steps[0].starts_with("type \"ada\" into [") && steps[0].contains("\"To\"")),
        );
        has(&|e| matches!(e, Event::Saw { text, failed: false, .. } if text.contains("Invoice 7")));
        has(&|e| matches!(e, Event::Saw { image: Some(i), .. } if i.len() > 1000));
        // Both questions with what the user saw, and their answers.
        let asked: Vec<_> = all
            .iter()
            .filter_map(|e| match e {
                Event::Asked {
                    id, picture, page, ..
                } => {
                    assert!(picture.is_some() && page.context.contains("Invoice 7"));
                    Some(id.clone())
                }
                _ => None,
            })
            .collect();
        let answers: Vec<_> = all
            .iter()
            .filter_map(|e| match e {
                Event::Answered {
                    id,
                    outcome,
                    lasting,
                    ..
                } => {
                    assert!(asked.contains(id));
                    Some((*outcome, *lasting))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            (asked.len(), answers),
            (2, vec![(Outcome::Denied, false), (Outcome::Allowed, true)])
        );
        // Why each request went through.
        has(
            &|e| matches!(e, Event::Passed { kind: Some(Kind::Delete), what, why } if what.contains("/api/items/7/delete") && why.contains("allowed")),
        );
        has(
            &|e| matches!(e, Event::Passed { kind: Some(Kind::Change), what, .. } if what.contains("/api/rename")),
        );
        // The same in short, and found again by what was on the page.
        let names = || vec![p.name.clone()];
        let d = engine.digests(names()).await.unwrap().remove(0);
        assert_eq!((d.asked, d.allowed, d.refused), (2, 1, 1), "{d:?}");
        assert_eq!((d.took_over, d.unanswered), (1, 0), "{d:?}");
        assert_eq!(d.health, Health::Whole);
        assert!(
            d.steps >= 5 && d.sites.contains(&"app.localhost".into()),
            "{d:?}"
        );
        let f = engine
            .search_history(names(), "invoice TIDY")
            .await
            .unwrap();
        assert!(f[0].count > 0 && f[0].hits[0].text.contains("Invoice 7"));
        assert!(
            engine
                .search_history(names(), "no-such-word")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            engine
                .digests(vec!["../x".into()])
                .await
                .unwrap()
                .is_empty()
        );
        let t = engine.export_session(&p.name).await.unwrap();
        assert!(t.contains("YOU WERE ASKED") && t.contains("YOU DID NOT ALLOW"));
        let took = all.iter().position(|e| matches!(e, Event::TookOver));
        let gave = all.iter().position(|e| matches!(e, Event::GaveBack));
        assert!(took.unwrap() < gave.unwrap());
        assert!(matches!(all.last(), Some(Event::Closed { .. })));

        // Somebody edits the file.
        let file = engine.config().vault.dir.join("history");
        let file = file.join(format!("{}.book", p.name));
        let mut raw = std::fs::read(&file).unwrap();
        raw[100] ^= 1;
        std::fs::write(&file, &raw).unwrap();
        let r = engine.past_session(&p.name).await.unwrap();
        assert!(matches!(r.health, Health::Altered(_)));
        assert!(events(&r)[0].is_none() && events(&r)[1].is_some());
        let bad = engine.check_history().await.unwrap();
        assert!(bad.iter().any(|(n, _)| *n == p.name), "{bad:?}");
        raw[100] ^= 1;
        std::fs::write(&file, &raw).unwrap();
        assert!(find().await.is_some());

        // What is open when Airlock closes ends properly too.
        let a = Agent::open_in(u.tools.clone(), open).await;
        engine.shutdown().await;
        let h = engine.history().await.unwrap();
        let p = h
            .sessions
            .iter()
            .find(|p| p.about.session == a.session)
            .unwrap();
        let r = engine.past_session(&p.name).await.unwrap();
        assert_eq!(r.health, Health::Whole);
    });
}

#[test]
fn what_is_chosen_by_name_is_judged_like_any_click() {
    run(async {
        let s = site(|r| match r.path.split('?').next().unwrap() {
            "/login" => html("<script>localStorage.a = 1</script>signed in"),
            "/" => html(
                r#"<button aria-haspopup=menu aria-expanded=false aria-controls=m onclick="m.hidden = !m.hidden">More</button>
                <ul id=m role=menu hidden><li role=menuitem onclick="o.textContent = 'renamed'; m.hidden = true">Rename</li><li role=menuitem onclick="o.textContent = 'deleted'; m.hidden = true">Delete</li></ul>
                <button onclick="o.textContent = 'sent'">Send</button><p id=o>ready</p>"#,
            ),
            _ => html("not found").status(404),
        })
        .await;
        let open = account("chooser", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let more = a.find("\"More\"");
        let pick = |v: &str| json!([{ "action": "select", "ref": more, "values": [v] }]);
        a.act(pick("Rename")).await;
        assert!(a.page().await.contains("renamed"), "{}", a.last);
        let p = u.during(&mut a, pick("Delete"), Answer::Deny).await;
        assert_eq!(p.question.kind, Some(Kind::Delete));
        assert_eq!(p.question.page.label, "Delete");
        assert!(a.last.contains("DECLINED"), "{}", a.last);
        assert!(!a.page().await.contains("deleted"), "{}", a.last);
        u.during(&mut a, pick("Delete"), Answer::AllowOnce).await;
        assert!(a.page().await.contains("deleted"), "{}", a.last);
        let p = u
            .during(
                &mut a,
                json!([{ "action": "click", "name": "Send" }]),
                Answer::Deny,
            )
            .await;
        assert_eq!(p.question.kind, Some(Kind::Send));
        assert!(!a.page().await.contains("sent"), "{}", a.last);
        u.end(a).await;
    });
}

#[test]
fn each_click_of_a_choice_is_agreed_to_by_itself() {
    run(async {
        let s = site(|r| match r.path.split('?').next().unwrap() {
            "/login" => html("<script>localStorage.a = 1</script>signed in"),
            "/" => html(
                r#"<button aria-haspopup=menu aria-expanded=false aria-controls=m onclick="m.hidden = !m.hidden">Delete</button>
                <ul id=m role=menu hidden><li role=menuitem onclick="o.textContent += ' account'; m.hidden = true">Delete account permanently</li></ul>
                <div role=combobox tabindex=0 aria-label=Bills aria-expanded=false aria-controls=l onclick="l.hidden = false">None</div>
                <ul id=l role=listbox aria-multiselectable=true hidden><li role=option onclick="pay(this)">Pay $1</li><li role=option onclick="pay(this)">Pay $10000</li></ul>
                <p id=o>done:</p><script>const pay = e => { e.setAttribute('aria-selected', true); o.textContent += ' ' + e.textContent; }</script>"#,
            ),
            _ => html("not found").status(404),
        })
        .await;
        let open = account("each", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        for (what, values, kind, second, done) in [
            (
                "button \"Delete\"",
                json!(["Delete account permanently"]),
                Kind::Delete,
                "Delete account permanently",
                "done:",
            ),
            (
                "combobox \"Bills\"",
                json!(["Pay $1", "Pay $10000"]),
                Kind::Payment,
                "Pay $10000",
                "done: Pay $1",
            ),
        ] {
            let steps = json!([{ "action": "select", "ref": a.find(what), "values": values }]);
            tokio::join!(a.try_act(steps), async {
                let first = u.asked().await;
                assert_eq!(first.question.kind, Some(kind));
                assert!(u.approvals.answer(first.id, Answer::AllowOnce));
                let next = u.asked().await;
                assert_eq!(next.question.page.label, second);
                assert!(u.approvals.answer(next.id, Answer::Deny));
            });
            assert!(a.last.contains("DECLINED"), "{}", a.last);
            let t = a.page().await;
            let line = t.lines().find(|l| l.contains("done:")).unwrap();
            assert!(line.trim().ends_with(done), "{line}");
        }
        u.end(a).await;
    });
}

/// What the user is shown is cut to size too, and the history keeps it.
#[test]
fn questions_and_records_are_not_cut_through_a_secret() {
    const TOKEN: &str = "ghs_16C7e42F292c6912E7710c838347Ae178B4a";
    /// So long that a cut to `n` characters leaves ten of the token.
    fn cut(n: usize) -> String {
        format!("{} {TOKEN} and more", "x".repeat(n - 12))
    }
    run(async {
        let s = site(|r| match r.path.split(['?', '/']).nth(1).unwrap() {
            "login" => html("signed in").header("Set-Cookie", &format!("sid={TOKEN}; HttpOnly; Path=/")),
            "api" => typed("text/plain", "ok"),
            _ => {
                let origin = format!("POST http://{}", r.host).len();
                let path = "x".repeat(188 - "/api/items/delete/".len() - origin);
                html(&format!(
                    r#"<table><tr><td>{row}<td><button aria-label="Delete {name}" onclick="fetch('/api/items/delete/{path},{TOKEN}', {{ method: 'DELETE' }})">b</button></table>
                    <form><input aria-label="{label}" value="{value}"><input type=hidden name=h value="{hidden}"><button type=button aria-label="Delete the draft">c</button></form>
                    <button onclick="fetch('/api/checkout', {{ method: 'POST', body: JSON.stringify({{ note: '{value}' }}) }})">Json</button>
                    <button onclick="fetch('/api/checkout', {{ method: 'POST', body: new URLSearchParams({{ note: '{value}' }}) }})">Fields</button>
                    <button onclick="fetch('/api/checkout', {{ method: 'POST', body: '{text}' }})">Text</button>
                    <button onclick="confirm('Delete {message}')">Dialog</button>"#,
                    row = cut(500),
                    name = cut(200 - "Delete ".len()),
                    label = cut(80),
                    value = cut(500),
                    hidden = cut(61),
                    text = cut(1000),
                    message = cut(500 - "Delete ".len()),
                ))
            }
        })
        .await;
        let open = account("cut", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let engine = u.tools.engine().clone();
        let mut asked = Vec::new();
        for what in [
            "\"Delete xx",
            "\"Delete the draft\"",
            "\"Json\"",
            "\"Fields\"",
            "\"Text\"",
            "\"Dialog\"",
        ] {
            let mut steps = click(&mut a, what).await;
            steps[0]["dialog"] = "accept".into();
            let p = u.during(&mut a, steps, Answer::AllowOnce).await;
            asked.push((what, serde_json::to_string(&p).unwrap()));
        }
        // The agent's own words are cut as well.
        a.try_act(json!([{ "action": "ask_user", "text": cut(2000) }, { "action": "wait", "text": cut(2000), "ms": 1 }]))
            .await;
        let id = a.session.clone();
        a.close().await;
        let past = engine.history().await.unwrap().sessions;
        let past = past.iter().find(|p| p.about.session == id).unwrap();
        for e in engine.past_session(&past.name).await.unwrap().entries {
            asked.push(("history", serde_json::to_string(&e.unwrap()).unwrap()));
        }
        let mut found = Vec::new();
        for (what, t) in &asked {
            for (at, _) in t.match_indices(&TOKEN[..5]) {
                // Shown whole to the user, who has to see what they agree to.
                let whole = *what != "history" && t[at..].starts_with(TOKEN);
                if !whole {
                    found.push(format!("{what}: {:.90}", &t[at.saturating_sub(40)..]));
                }
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
        let all: String = asked.into_iter().map(|(_, t)| t).collect();
        assert!(all.matches("xx (hidden)…").count() >= 10, "{all}");
        u.tools.engine().shutdown().await;
    });
}

/// The user is shown the tab that they are asked about, and agents find theirs again.
#[test]
fn the_user_is_taken_to_the_tab_they_are_asked_about() {
    run(async {
        let s = site(|r| html(&format!("<h1>Page {}</h1>", r.path))).await;
        let u = User::with_patience(700);
        let mut a = Agent::open_in(u.tools.clone(), json!({ "url": s.url("app", "/a") })).await;
        let session = u.tools.engine().session(&a.session).await.unwrap();
        for p in ["/b", "/c"] {
            let go = json!([{ "action": "navigate", "url": s.url("app", p), "new_tab": true }]);
            a.act_in("t1", go).await;
        }
        let shown = || {
            session
                .info()
                .tabs
                .into_iter()
                .find(|t| t.active)
                .unwrap()
                .id
        };
        let ask = json!([{ "action": "ask_user", "text": "Look" }]);
        a.try_act_in("t2", ask.clone()).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        // The others go on, and the user comes only now.
        assert!(a.page().await.contains("Page /a"), "{}", a.last);
        a.act(json!([{ "action": "press", "key": "x" }])).await;
        assert_eq!(shown(), 1);
        session.take_control().unwrap();
        assert_eq!(shown(), 2);
        // Asking again does not turn the page over while they are at it.
        let look = UserInput::SwitchTab { tab: 3 };
        session.user_input(look).await.unwrap();
        a.try_act_in("t2", ask.clone()).await;
        assert!(
            a.last.contains("AWAITING_USER") && a.last.contains("this is t2"),
            "{}",
            a.last
        );
        assert_eq!(shown(), 3);
        tokio::join!(a.try_act_in("t2", ask), async {
            let p = u.asked().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            session.give_back();
            assert!(u.approvals.answer(p.id, Answer::AllowOnce));
        });
        assert!(
            a.last.contains("ok") && a.last.contains("this is t2"),
            "{}",
            a.last
        );
        assert!(a.page().await.contains("Page /a"), "{}", a.last);
        // A call that named no tab may have asked for just that, also if it could not wait and
        // others have been at work since.
        let ask = json!([{ "action": "ask_user", "text": "Show me the page" }]);
        a.try_act(ask).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        a.act_in("t2", json!([{ "action": "press", "key": "x" }]))
            .await;
        session.take_control().unwrap();
        let look = UserInput::SwitchTab { tab: 3 };
        session.user_input(look).await.unwrap();
        session.give_back();
        a.act(json!([{ "action": "press", "key": "x" }])).await;
        assert!(a.page().await.contains("Page /c"), "{}", a.last);
        u.end(a).await;
    });
}

/// The user takes over while a call is running, looks at another tab and gives the page back.
#[test]
fn a_call_goes_on_in_its_own_tab_after_the_user() {
    run(async {
        let s = site(|r| {
            html(&format!(
                "<h1>Page {}</h1><p id=k>keys 0</p><script>let n = 0;
                addEventListener('keydown', () => k.textContent = 'keys ' + ++n)</script>
                <button onclick=\"setTimeout(() => window.open('/popup'), 3000)\">Later</button>",
                r.path
            ))
        })
        .await;
        let u = User::with_patience(700);
        let mut a = Agent::open_in(u.tools.clone(), json!({ "url": s.url("app", "/a") })).await;
        let session = u.tools.engine().session(&a.session).await.unwrap();
        for p in ["/b", "/c"] {
            let go = json!([{ "action": "navigate", "url": s.url("app", p), "new_tab": true }]);
            a.act_in("t1", go).await;
        }
        let steps = json!([{ "action": "wait", "ms": 1200 }, { "action": "press", "key": "x" }]);
        let visit = |to: Option<u32>| {
            let session = session.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(400)).await;
                session.take_control().unwrap();
                if let Some(tab) = to {
                    let look = UserInput::SwitchTab { tab };
                    session.user_input(look).await.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
                session.give_back();
            }
        };
        tokio::join!(a.act_in("t2", steps.clone()), visit(Some(1)));
        assert!(
            a.last.contains("Page /b") && a.last.contains("keys 1"),
            "{}",
            a.last
        );

        // Taking over shows them the tab in which something else was asked.
        let ask = json!([{ "action": "ask_user", "text": "Look" }]);
        a.try_act_in("t3", ask).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        tokio::join!(a.act_in("t2", steps.clone()), visit(None));
        assert!(
            a.last.contains("this is t2") && a.last.contains("keys 2"),
            "{}",
            a.last
        );
        // Also a call that names no tab does not go on there.
        let ask = json!([{ "action": "ask_user", "text": "Look again" }]);
        a.try_act_in("t3", ask).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        tokio::join!(a.act(steps.clone()), visit(None));
        assert!(
            a.last.contains("t1* ") && a.last.contains("keys 1"),
            "{}",
            a.last
        );
        // Nor when they were looking at another.
        tokio::join!(a.act(steps), visit(Some(3)));
        assert!(
            a.last.contains("Page /a") && a.last.contains("keys 2"),
            "{}",
            a.last
        );
        for (tab, keys) in [("t1", "keys 2"), ("t2", "keys 2"), ("t3", "keys 0")] {
            let t = a.observe(json!({ "tab": tab })).await;
            assert!(t.contains(keys), "{tab}: {t}");
        }
        // The same request in two tabs are two.
        let before = u.approvals.pending().len();
        let ask = json!([{ "action": "ask_user", "text": "Same" }]);
        for tab in ["t1", "t2", "t2"] {
            a.try_act_in(tab, ask.clone()).await;
            assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        }
        assert_eq!(u.approvals.pending().len(), before + 2);
        // Takes over, looks at a tab if one is given, and gives back when a window has opened.
        let until_window = |to: Option<u32>| {
            let session = session.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let before = session.info().tabs.len();
                session.take_control().unwrap();
                if let Some(tab) = to {
                    let look = UserInput::SwitchTab { tab };
                    session.user_input(look).await.unwrap();
                }
                while session.info().tabs.len() == before {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                let shown = session.info().tabs.into_iter().find(|t| t.active);
                session.give_back();
                shown.unwrap().id
            }
        };
        let later = json!([{ "action": "click", "name": "Later" }]);
        let steps = json!([{ "action": "wait", "ms": 4500 }, { "action": "press", "key": "x" }]);
        let in_window = |t: &str| t.contains("Page /popup") && t.contains("keys 1");
        // A window that the tab of the call opens while the user looks elsewhere leaves them there.
        a.act_in("t2", later.clone()).await;
        let (_, shown) = tokio::join!(a.act_in("t2", steps.clone()), until_window(Some(1)));
        assert_eq!(shown, 1);
        assert!(in_window(&a.last), "{}", a.last);
        // One that they open themselves in another tab is not for the call.
        a.act_in("t1", later.clone()).await;
        let (_, shown) = tokio::join!(a.act_in("t2", steps.clone()), until_window(Some(1)));
        assert!(shown > 4, "{shown}");
        assert!(
            a.last.contains("Page /b") && !a.last.contains("this call goes on in it"),
            "{}",
            a.last
        );
        // The same as at first if they only look at the page that opens it.
        a.act_in("t2", later.clone()).await;
        tokio::join!(a.act_in("t2", steps.clone()), until_window(None));
        assert!(in_window(&a.last), "{}", a.last);
        a.act(later).await;
        tokio::join!(a.act(steps), until_window(None));
        assert!(in_window(&a.last), "{}", a.last);
        u.end(a).await;
    });
}

/// One agent's step is allowed. What the page of another agent sends meanwhile is not.
#[test]
fn files_go_only_to_the_tab_they_are_for() {
    run(async {
        let s = mail().await;
        let u = User::new();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("one.txt");
        std::fs::write(&file, "first").unwrap();
        let open = json!({ "url": s.url("app", "/upload") });
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let go = json!([{ "action": "navigate", "url": s.url("app", "/upload"), "new_tab": true }]);
        a.act_in("t1", go).await;
        a.page().await;
        let nothing = a.find("\"Nothing\"");
        // It asks for a file while the first page is about to get one.
        a.act_in("t2", json!([{ "action": "click", "name": "Soon" }]))
            .await;
        let steps = json!([{ "action": "upload", "ref": nothing, "files": [file] }]);
        u.during(&mut a, steps, Answer::AllowOnce).await;
        assert!(a.last.contains("did not ask for a file"), "{}", a.last);
        let t = a.observe(json!({ "tab": "t2" })).await;
        assert!(t.contains("the page asked for a file"), "it did: {t}");
        assert!(!t.contains("one.txt"), "{t}");
        u.end(a).await;
    });
}

#[test]
fn a_change_in_another_tab_is_a_question_of_its_own() {
    run(async {
        let s = mail().await;
        let mut open = account("changes", &s, Guard::EveryChange).await;
        open["url"] = s.url("app", "/mine").into();
        let u = User::with_patience(3000);
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let go = json!([{ "action": "navigate", "url": s.url("app", "/theirs"), "new_tab": true }]);
        a.act_in("t1", go).await;
        for (i, theirs) in [Answer::AllowOnce, Answer::Deny].into_iter().enumerate() {
            let mine = match i {
                0 => Answer::Deny,
                _ => Answer::AllowOnce,
            };
            let click = json!([{ "action": "click", "name": "Mine" }]);
            tokio::join!(a.try_act_in("t1", click), async {
                for _ in 0..2 {
                    let p = u.asked().await;
                    let is_mine = p.question.page.label.contains("/api/mine");
                    let answer = if is_mine { mine } else { theirs };
                    assert!(u.approvals.answer(p.id, answer));
                }
            });
            assert_eq!(s.hits("/api/mine").len(), i, "{}", a.last);
            assert_eq!(s.hits("/api/theirs").len(), 1, "{}", a.last);
            assert!(!a.last.contains("/api/theirs"), "{}", a.last);
        }
        // Nor does a call wait for what is asked about another tab.
        let click = json!([{ "action": "click", "name": "Theirs" }]);
        a.try_act_in("t2", click).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        let key = json!([{ "action": "press", "key": "x" }]);
        let start = std::time::Instant::now();
        a.act_in("t1", key).await;
        assert!(start.elapsed() < Duration::from_secs(3), "{}", a.last);
        // Nor does its own question.
        let click = json!([{ "action": "click", "name": "Mine" }]);
        tokio::join!(
            a.act_in("t1", click),
            u.answer("/api/mine", Answer::AllowOnce)
        );
        s.has("/api/mine", 2).await;
        u.end(a).await;
    });
}

#[test]
fn an_answer_covers_the_page_that_opened_the_window() {
    run(async {
        let s = mail().await;
        let mut open = account("windows", &s, Guard::Sensitive).await;
        open["url"] = s.url("app", "/opener").into();
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let window = json!([{ "action": "click", "name": "Window" }]);
        a.act(window).await;
        // Asked once.
        u.click(&mut a, "\"Delete\"", Answer::AllowOnce).await;
        assert!(!a.last.contains("FAILED"), "{}", a.last);
        assert_eq!(s.hits("/api/items/9/delete").len(), 1);
        u.end(a).await;
    });
}

#[test]
fn an_answer_is_for_the_tab_of_the_step() {
    run(async {
        let s = mail().await;
        let open = account("tabs", &s, Guard::Sensitive).await;
        let u = User::new();
        let mut a = Agent::open_in(u.tools.clone(), open).await;
        let other =
            json!([{ "action": "navigate", "url": s.url("app", "/later"), "new_tab": true }]);
        let steps = click(&mut a, "\"Delete\"").await;
        a.act_in("t1", other).await;
        // It sends its request when the first page has sent the one that was allowed.
        let (_, asked) = tokio::join!(a.try_act_in("t1", steps), async {
            let p = u.asked().await;
            assert!(u.approvals.answer(p.id, Answer::AllowOnce));
            let p = u.asked().await;
            let label = p.question.page.label.clone();
            assert!(u.approvals.answer(p.id, Answer::Deny));
            label
        });
        assert!(asked.contains("/api/items/8/delete"), "{asked}");
        assert_eq!(s.hits("/api/items/7/delete").len(), 1);
        assert_eq!(s.hits("/api/items/8/delete").len(), 0);
        u.end(a).await;
    });
}

/// Opens `/beside` in two tabs of an account.
async fn two_beside(name: &str, s: &Site, ms: u64) -> (User, Agent) {
    let mut open = account(name, s, Guard::Sensitive).await;
    open["url"] = s.url("app", "/beside?1").into();
    if name == "shared" {
        // Its first page leaves for another site.
        let sites = ["app.localhost", "other.localhost"];
        sign_in("shared-both", &s.url("app", "/login"), &sites).await;
        open["account"] = "shared-both".into();
    }
    let u = User::with_patience(ms);
    let mut a = Agent::open_in(u.tools.clone(), open).await;
    let url = s.url("app", "/beside?2");
    let go = json!([{ "action": "navigate", "url": url, "new_tab": true }]);
    a.act_in("t1", go).await;
    (u, a)
}

#[test]
fn a_dialog_that_waits_leaves_other_tabs_alone() {
    run(async {
        let s = mail().await;
        let (u, mut a) = two_beside("dialogs", &s, 1500).await;
        let click = |name: &str| json!([{ "action": "click", "name": name, "dialog": "accept" }]);
        a.act_in("t2", click("Window")).await;
        a.try_act_in("t2", click("It")).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        // One in another tab is asked about as well.
        tokio::join!(
            a.act_in("t1", click("Ask")),
            u.answer("delete 1", Answer::AllowOnce)
        );
        assert!(a.last.contains("yes"), "{}", a.last);
        // Also with the same words, and each answer is for one of them.
        a.try_act_in("t1", click("It")).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        let asked = u.approvals.pending();
        assert_eq!(asked.len(), 2);
        let newest = asked.iter().map(|p| p.id).max().unwrap();
        assert!(u.approvals.answer(newest, Answer::Deny));
        // When the tab is closed, its window does not wait for the answer any more.
        let key = json!([{ "action": "press", "key": "x" }]);
        a.try_act_in("t3", key.clone()).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        a.act_in("t1", json!([{ "action": "close_tab", "tab": "t2" }]))
            .await;
        a.act_in("t3", key).await;
        // Nor is an answer kept for the next one who asks the same.
        assert!(u.approvals.pending().is_empty());
        u.end(a).await;
    });
}

#[test]
fn what_a_window_did_is_told_in_the_tab_that_opened_it() {
    run(async {
        let s = mail().await;
        let (u, mut a) = two_beside("away", &s, 1500).await;
        let away = json!([{ "action": "click", "name": "Away" }]);
        a.act_in("t2", away).await;
        assert!(!a.last.contains("blocked"), "{}", a.last);
        tokio::time::sleep(Duration::from_millis(4500)).await;
        let t = a.observe(json!({ "tab": "t1" })).await;
        assert!(!t.contains("blocked") && !t.contains("/away"), "{t}");
        let t = a.observe(json!({ "tab": "t2" })).await;
        assert!(t.contains("blocked") && t.contains("/away"), "{t}");
        u.end(a).await;
    });
}

#[test]
fn a_shared_worker_works_for_the_tab_that_uses_it() {
    run(async {
        let s = mail().await;
        let (u, mut a) = two_beside("shared", &s, 1500).await;
        let click = json!([{ "action": "click", "name": "Shared" }]);
        // The first tab has started it.
        a.try_act_in("t2", click.clone()).await;
        assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        let key = json!([{ "action": "press", "key": "x" }]);
        a.act_in("t1", key).await;
        // It goes on without that one, which leaves for another page and is then closed.
        let leave = json!([{ "action": "navigate", "url": s.url("other", "/shop") }]);
        for gone in [leave, json!([{ "action": "close_tab" }])] {
            u.answer("/items/2/", Answer::Deny).await;
            a.act_in("t1", gone).await;
            a.try_act_in("t2", click.clone()).await;
            assert!(a.last.contains("AWAITING_USER"), "{}", a.last);
        }
        u.answer("/items/2/", Answer::AllowOnce).await;
        s.has("/api/items/2/delete", 1).await;
        u.end(a).await;
    });
}

#[test]
fn a_window_can_ask_in_the_page_that_opened_it() {
    run(async {
        let s = mail().await;
        let (u, mut a) = two_beside("opener", &s, 5000).await;
        a.act_in("t2", json!([{ "action": "click", "name": "Window" }]))
            .await;
        let ask = json!([{ "action": "click", "name": "Ask there", "dialog": "accept" }]);
        tokio::join!(
            a.act_in("t3", ask),
            u.answer("delete this", Answer::AllowOnce)
        );
        assert!(a.last.contains("yes"), "{}", a.last);
        u.end(a).await;
    });
}

/// What was allowed in one tab and has sent nothing yet is not for a worker that another tab uses.
#[test]
fn a_late_request_of_a_shared_worker_is_asked_about() {
    run(async {
        let s = mail().await;
        let (u, mut a) = two_beside("later", &s, 6000).await;
        let later = json!([{ "action": "click", "name": "Shared at last" }]);
        a.act_in("t2", later).await;
        let ask = json!([{ "action": "click", "name": "Ask", "dialog": "accept" }]);
        tokio::join!(a.act_in("t1", ask), u.answer("delete 1", Answer::AllowOnce));
        assert!(a.last.contains("yes"), "{}", a.last);
        u.answer("/items/2/", Answer::Deny).await;
        assert_eq!(s.hits("/api/items/2/delete").len(), 0);
        u.end(a).await;
    });
}

/// What is allowed in one tab is not for the worker of another from elsewhere on the same site.
#[test]
fn an_answer_is_not_for_workers_of_other_origins() {
    run(async {
        let s = mail().await;
        let (u, mut a) = two_beside("origins", &s, 6000).await;
        let elsewhere = mail().await;
        let url = elsewhere.url("app", "/beside?3");
        let go = json!([{ "action": "navigate", "url": url }]);
        a.act_in("t2", go).await;
        let later = json!([{ "action": "click", "name": "Shared later" }]);
        a.act_in("t1", later).await;
        let slow = json!([{ "action": "click", "name": "Delete slowly" }]);
        tokio::join!(
            a.act_in("t2", slow),
            u.answer("Delete slowly", Answer::AllowOnce)
        );
        u.answer("/items/1/", Answer::Deny).await;
        assert_eq!(elsewhere.hits("/api/slow/delete").len(), 1);
        assert_eq!(s.hits("/api/items/1/delete").len(), 0);
        u.end(a).await;
    });
}

/// Opens a session the way the app does for a task.
async fn task(u: &User, open: &Value, limit: Guard) -> Agent {
    let s = u
        .tools
        .open_session(OpenOptions {
            account: open["account"].as_str().map(Into::into),
            goal: "Tidy up".into(),
            limit: Some(limit),
            task: Some("t1".into()),
            agent: Some("Model".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut a = Agent {
        tools: u.tools.clone(),
        session: s.id.clone(),
        last: String::new(),
    };
    a.act(json!([{ "action": "navigate", "url": open["url"] }]))
        .await;
    a
}

#[test]
fn a_task_is_watched_as_closely_as_it_was_given() {
    run(async {
        let s = mail().await;
        let u = User::new();
        let open = json!({ "url": s.url("app", "/") });
        // Without an account too.
        let mut a = task(&u, &open, Guard::Sensitive).await;
        let p = u.click(&mut a, "\"Delete\"", Answer::Deny).await;
        assert_eq!(p.question.kind, Some(Kind::Delete));
        assert_eq!(p.question.task.as_deref(), Some("t1"));
        assert_eq!(p.question.agent.as_deref(), Some("Model"));
        let p = u.click(&mut a, "\"Continue\"", Answer::AllowOnce).await;
        assert_eq!(p.question.kind, Some(Kind::Payment));
        let steps = click(&mut a, "\"Rename\"").await;
        a.act(steps).await;
        a.close().await;
        assert_eq!(s.hits("/api/items").len(), 0);
        assert_eq!(s.hits("/api/checkout").len(), 1);
        assert_eq!(s.hits("/api/rename").len(), 1);

        let mut a = task(&u, &open, Guard::EveryChange).await;
        let p = u.click(&mut a, "\"Rename\"", Answer::AllowOnce).await;
        assert_eq!(p.question.kind, Some(Kind::Change));
        a.close().await;

        let mut a = task(&u, &open, Guard::ReadOnly).await;
        let steps = click(&mut a, "\"Rename\"").await;
        a.act(steps).await;
        assert!(a.last.contains("this session is read-only"), "{}", a.last);
        a.close().await;
        assert_eq!(s.hits("/api/rename").len(), 2);

        // The account may be stricter, and so may the task.
        for (name, own, limit) in [
            ("strict-account", Guard::ReadOnly, Guard::Sensitive),
            ("strict-task", Guard::Sensitive, Guard::ReadOnly),
        ] {
            let open = account(name, &s, own).await;
            let mut a = task(&u, &open, limit).await;
            let steps = click(&mut a, "\"Delete\"").await;
            a.try_act(steps).await;
            assert!(a.last.contains("READ_ONLY_ACCOUNT"), "{}", a.last);
            a.close().await;
        }
        u.tools.engine().shutdown().await;
    });
}

#[test]
fn a_paused_agent_waits_with_its_next_step() {
    run(async {
        let s = mail().await;
        let u = User::new();
        let mut a = task(&u, &json!({ "url": s.url("app", "/") }), Guard::Sensitive).await;
        let session = u.tools.engine().session(&a.session).await.unwrap();
        let steps = click(&mut a, "\"Rename\"").await;
        session.set_pause(Pause::Hold);
        assert!(session.info().paused);
        // Looking changes nothing.
        a.page().await;
        let went_on = async {
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(s.hits("/api/rename").len(), 0);
            session.set_pause(Pause::Off);
        };
        tokio::join!(a.act(steps.clone()), went_on);
        s.has("/api/rename", 1).await;

        session.set_pause(Pause::Hold);
        let hears = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            session.set_pause(Pause::Refuse);
        };
        let two = json!([{ "action": "wait", "ms": 1 }, steps[0]]);
        tokio::join!(a.try_act(two), hears);
        assert!(a.last.contains("PAUSED"), "{}", a.last);
        assert!(a.last.contains("FAILED at step 1"), "{}", a.last);
        // Whoever takes the page and gives it back wants the agent to go on.
        session.take_control().unwrap();
        session.give_back();
        a.act(steps).await;
        s.has("/api/rename", 2).await;
        u.end(a).await;
    });
}

#[test]
fn what_is_said_is_in_the_record_but_never_a_stored_password() {
    run(async {
        let s = mail().await;
        let open = account("talk", &s, Guard::Sensitive).await;
        let u = User::new();
        let engine = u.tools.engine();
        let login = Login {
            url: s.url("app", "/login"),
            user: "ada".into(),
            password: "correct-horse-battery".into(),
            totp: None,
        };
        engine.set_login("talk", Some(login)).await.unwrap();
        let a = task(&u, &open, Guard::Sensitive).await;
        let session = engine.session(&a.session).await.unwrap();
        let read = session.user_wrote("Sign in with correct-horse-battery, please");
        assert!(
            !read.contains("battery") && read.contains("please"),
            "{read}"
        );
        let mut grow = session.entries_grow();
        grow.mark_unchanged();
        session.agent_wrote("Done, with correct-horse-battery");
        assert!(grow.has_changed().unwrap());
        // Whoever watches sees the same at once.
        let live = serde_json::to_string(&session.entries(0)).unwrap();
        assert!(live.contains("said") && live.contains("please"), "{live}");
        assert!(!live.contains("battery"), "{live}");
        a.close().await;
        let past = engine.history().await.unwrap().sessions;
        let past = past
            .into_iter()
            .find(|p| {
                p.about.task.as_deref() == Some("t1") && p.about.account.as_deref() == Some("talk")
            })
            .unwrap();
        assert_eq!(past.about.agent.as_deref(), Some("Model"));
        let text = engine.export_session(&past.name).await.unwrap();
        assert!(text.contains("YOU WROTE:") && text.contains("The agent wrote:"));
        assert!(text.contains("Your task: Tidy up"), "{text}");
        assert!(!text.contains("battery"), "{text}");
        let found = engine.search_history(vec![past.name], "please").await;
        assert_eq!(found.unwrap()[0].count, 1);
        engine.shutdown().await;
    });
}
