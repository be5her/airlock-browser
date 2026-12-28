//! Sensitive steps against a real browser: what is asked, and what gets through.

mod support;

use std::sync::Arc;
use std::time::Duration;

use airlock_core::approvals::{Answer, Approvals, Listener, Pending};
use airlock_core::vault::Guard;
use airlock_core::{Engine, EngineConfig, Kind, Toolbox, UserInput};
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
            <table><tr><td>Invoice 7<td><button onclick="post('/api/items/7/delete')">Delete</button></table>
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
            <button>Nothing</button>"#,
        ),
        "/code" => html(
            r#"<label>Password <input id=p type=password></label><button onclick="o.textContent = 'length ' + p.value.length">Check</button><p id=o></p>"#,
        ),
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
        // Agreed to for the rest of the session.
        a.page().await;
        let steps = click(&mut a, "\"Continue\"").await;
        a.act(steps).await;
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
        assert!(
            a.last.contains("one.txt=first,two.txt=second"),
            "{}",
            a.last
        );
        a.page().await;
        let steps = up(&a.find("\"Attach\""), json!([two]));
        u.during(&mut a, steps, Answer::AllowOnce).await;
        assert!(a.page().await.contains("two.txt=second"), "{}", a.last);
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
