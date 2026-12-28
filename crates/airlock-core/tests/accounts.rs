//! Signed-in sessions against a real browser.

mod support;

use serde_json::json;
use support::*;

const TOKEN: &str = "ghs_16C7e42F292c6912E7710c838347Ae178B4a";

/// A site whose /login signs the visitor in with every kind of storage there is.
async fn shop() -> Site {
    site(|r| {
        let cookie = |name: &str| {
            r.headers
                .lines()
                .find_map(|l| l.strip_prefix("Cookie: "))
                .and_then(|c| c.split("; ").find_map(|c| c.strip_prefix(&format!("{name}="))))
                .map(str::to_string)
        };
        let (path, query) = r.path.split_once('?').unwrap_or((&r.path, ""));
        match path {
            "/login" => html(&format!(
                r#"<script>
                localStorage.auth = JSON.stringify({{ user: '{query}', token: '{TOKEN}' }});
                sessionStorage.tab = 'tab-{query}';
                const o = indexedDB.open('keys', 3);
                o.onupgradeneeded = () => {{
                    const s = o.result.createObjectStore('k', {{ keyPath: 'id' }});
                    s.createIndex('when', 'when');
                    o.result.createObjectStore('loose', {{ autoIncrement: true }});
                }};
                o.onsuccess = () => {{
                    const t = o.result.transaction(['k', 'loose'], 'readwrite');
                    t.objectStore('k').put({{ id: 'a', when: new Date(86400000), raw: new Uint8Array([1, 2, 250]), big: 7n, map: new Map([['x', new Set([1])]]), $: 'dollar' }});
                    t.objectStore('loose').put('loose-{query}');
                    t.oncomplete = () => document.body.append('stored');
                }};</script>"#
            ))
            .header("Set-Cookie", &format!("sid={query}-{TOKEN}; HttpOnly; Path=/"))
            .header("Set-Cookie", "n=1; Path=/"),
            "/count" => {
                let n: u32 = cookie("n").and_then(|n| n.parse().ok()).unwrap_or(0);
                html(&format!("<p>count {n}</p>")).header("Set-Cookie", &format!("n={}; Path=/", n + 1))
            }
            "/out" => html("").status(302).header(
                "Location",
                &format!("http://other.localhost:{}/sso", r.host.split(':').nth(1).unwrap()),
            ),
            "/links" => html(&format!(
                r#"<a href="http://other.localhost:{0}/x?q=1">Leave</a> <a href="http://other.localhost:{0}/x" target=_blank>Popup</a>
                <a href="/out">Redirect</a> <a href="/who">Stay</a>
                <button onclick="window.open('http://other.localhost:{0}/x')">Script</button>
                <iframe src="http://other.localhost:{0}/embedded" width=300 height=60></iframe>"#,
                r.host.split(':').nth(1).unwrap()
            )),
            "/embedded" => html("<p>embedded widget</p>"),
            _ => html(&format!(
                r#"<p>cookie {}</p><p id=l></p><p id=s></p><p id=d></p><p id=e></p><script>
                l.textContent = 'local ' + (JSON.parse(localStorage.auth || '{{}}').user || 'none');
                e.textContent = 'echo ' + localStorage.auth;
                s.textContent = 'session ' + sessionStorage.tab;
                (async () => {{
                    if (!(await indexedDB.databases()).length) return d.textContent = 'idb none';
                    const o = indexedDB.open('keys');
                    o.onsuccess = () => {{
                        const t = o.result.transaction(['k', 'loose']);
                        const a = t.objectStore('k').index('when').getAll(), b = t.objectStore('loose').getAll();
                        t.oncomplete = () => {{ const r = a.result[0]; d.textContent = ['idb', o.result.version, r.when.getTime(), r.raw[2], typeof r.big, r.map.get('x').has(1), r.$, b.result[0]].join(' '); }};
                    }};
                }})();</script>"#,
                cookie("sid").unwrap_or("none".into())
            )),
        }
    })
    .await
}

#[test]
fn a_stored_login_comes_back_whole_and_stays_hidden() {
    run(async {
        let s = shop().await;
        sign_in("ada", &s.url("app", "/login?ada"), &["app.localhost"]).await;
        sign_in("bob", &s.url("app", "/login?bob"), &["app.localhost"]).await;
        let who = s.url("app", "/who");

        let mut a = Agent::open_with(json!({ "account": "ada", "url": who })).await;
        a.act(json!([{ "action": "wait", "text": "idb " }])).await;
        let t = a.page().await;
        for want in [
            "local ada",
            "session tab-ada",
            "idb 3 86400000 250 bigint true dollar loose-ada",
        ] {
            assert!(t.contains(want), "{want}: {t}");
        }
        // The page prints its own tokens; the agent must not see them.
        assert!(
            t.contains("cookie (hidden)") || t.contains("cookie ada-(hidden)"),
            "{t}"
        );
        assert!(t.contains("echo ") && !t.contains(&TOKEN[..12]), "{t}");

        // Another account and a session without one see nothing of it.
        let b = Agent::open_with(json!({ "account": "bob", "url": who })).await;
        assert!(
            b.last.contains("local bob") && !b.last.contains("ada"),
            "{}",
            b.last
        );
        let c = Agent::open(&who).await;
        assert!(
            c.last.contains("cookie none") && c.last.contains("local none"),
            "{}",
            c.last
        );

        // Neither the vault nor Chrome's scratch profile has it in the clear.
        a.act(json!([{ "action": "navigate", "url": who }])).await;
        let mut dirs = vec![test_vault().dir];
        for e in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
            let ours = format!("airlock-profile-{}-", std::process::id());
            if e.file_name().to_string_lossy().starts_with(&ours) {
                dirs.push(e.path());
            }
        }
        assert!(dirs.len() > 1);
        let mut files = 0;
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    dirs.push(e.path());
                } else if let Ok(raw) = std::fs::read(e.path()) {
                    files += 1;
                    let found = raw.windows(16).any(|w| w == &TOKEN.as_bytes()[..16]);
                    assert!(!found, "token in {:?}", e.path());
                }
            }
        }
        assert!(files > 5);
        for s in [a, b, c] {
            s.close().await;
        }
    });
}

#[test]
fn changes_made_while_working_are_kept() {
    run(async {
        let s = shop().await;
        sign_in("counter", &s.url("app", "/login?c"), &["app.localhost"]).await;
        let count = json!({ "account": "counter", "url": s.url("app", "/count") });
        let a = Agent::open_with(count.clone()).await;
        assert!(a.last.contains("count 1"), "{}", a.last);

        // One user at a time, here and in other processes.
        let busy = a.tools.call("open_session", count.clone()).await.unwrap();
        assert!(
            busy.as_text().contains("ACCOUNT_IN_USE"),
            "{}",
            busy.as_text()
        );
        assert!(busy.as_text().contains(&a.session), "{}", busy.as_text());
        let vault = a.tools.engine().vault().await.unwrap();
        assert!(vault.lease("counter").is_err());

        a.close().await;
        let a = Agent::open_with(count).await;
        assert!(a.last.contains("count 2"), "{}", a.last);
        // The deep state was not lost by a save that did not look at it.
        let mut a = a;
        a.act(json!([
            { "action": "navigate", "url": s.url("app", "/who") },
            { "action": "wait", "text": "loose-c" }
        ]))
        .await;
        a.close().await;
    });
}

#[test]
fn losing_the_cookie_jar_does_not_lose_the_login() {
    run(async {
        let s = shop().await;
        sign_in("crash", &s.url("app", "/login?z"), &["app.localhost"]).await;
        let engine = tools().await.engine().clone();
        let open = || airlock_core::OpenOptions {
            account: Some("crash".into()),
            ..Default::default()
        };
        let mut a =
            Agent::open_with(json!({ "account": "crash", "url": s.url("app", "/who") })).await;
        let session = engine.session(&a.session).await.unwrap();
        session.clear_cookies_for_test().await;
        let go = json!([{ "action": "navigate", "url": s.url("app", "/who") }]);
        assert!(a.act(go.clone()).await.contains("cookie none"));
        session.save_account(false).await.unwrap();
        assert!(!a.act(go).await.contains("cookie none"), "{}", a.last);
        // Closing every tab, as a user does with a window, must not lose it either.
        a.act(json!([{ "action": "close_tab" }])).await;
        assert!(session.is_empty());
        a.close().await;
        let again = engine.open_session(open()).await.unwrap();
        let a = Agent {
            tools: tools().await,
            session: again.id.clone(),
            last: String::new(),
        };
        let mut a = a;
        let t = a
            .act(json!([{ "action": "navigate", "url": s.url("app", "/who") }]))
            .await;
        assert!(!t.contains("cookie none") && t.contains("local z"), "{t}");
        a.close().await;
    });
}

#[test]
fn a_signed_in_session_stays_on_its_sites() {
    run(async {
        let s = shop().await;
        sign_in("pinned", &s.url("app", "/login?p"), &["app.localhost"]).await;
        let mut a =
            Agent::open_with(json!({ "account": "pinned", "url": s.url("app", "/links") })).await;
        assert!(a.last.contains("embedded widget"), "{}", a.last);
        for what in [
            "link \"Leave\"",
            "link \"Popup\"",
            "link \"Redirect\"",
            "button \"Script\"",
        ] {
            a.page().await;
            let t = a
                .act(json!([{ "action": "click", "ref": a.find(what) }]))
                .await;
            assert!(
                t.contains("tried to leave the sites of account"),
                "{what}: {t}"
            );
            let t = a.page().await;
            assert!(t.contains("Leave") && !t.contains("t2"), "{what}: {t}");
        }
        a.try_act(json!([{ "action": "navigate", "url": s.url("other", "/x") }]))
            .await;
        assert!(a.last.contains("ORIGIN_BLOCKED"), "{}", a.last);
        a.try_act(json!([{ "action": "navigate", "url": s.url("app", "/out") }]))
            .await;
        assert!(
            a.last.contains("airlock account login pinned"),
            "{}",
            a.last
        );
        assert_eq!(s.hits("/x").len() + s.hits("/sso").len(), 0);
        let t = a
            .act(json!([{ "action": "navigate", "url": s.url("app", "/who") }]))
            .await;
        assert!(t.contains("local p"), "{t}");
        a.close().await;
    });
}

#[test]
fn accounts_are_listed_and_errors_say_what_to_do() {
    run(async {
        let t = tools().await;
        let vault = t.engine().vault().await.unwrap();
        vault
            .add("fresh", "https://example.com/", vec!["example.com".into()])
            .unwrap();
        let list = t.call("list_accounts", json!({})).await.unwrap().as_text();
        assert!(
            list.contains("fresh: example.com (not signed in yet)"),
            "{list}"
        );
        for (name, code) in [
            ("fresh", "ACCOUNT_NOT_SIGNED_IN"),
            ("nobody", "ACCOUNT_NOT_FOUND"),
        ] {
            let r = t
                .call("open_session", json!({ "account": name }))
                .await
                .unwrap();
            assert!(r.is_error && r.as_text().contains(code), "{}", r.as_text());
        }
    });
}
