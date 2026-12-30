//! A step returns once the page is done with it, and not before: what comes late has to be
//! in the answer, whichever way it comes.
mod support;

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use serde_json::json;
use support::*;

/// One at a time. This is about time, and the tests would take it from each other.
fn alone<F: Future<Output = ()> + Send + 'static>(f: F) {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    run(f);
}

/// What waits may take longer. The macOS computers of CI let a timer of 10 ms take 30 to 40, and
/// pages are watched for longer where that is so.
const TIMERS_TAKE: f64 = if cfg!(target_os = "macos") { 2.0 } else { 1.0 };

/// Clicks "Go" on a page with this script, and checks what the answer has. Returns how many
/// seconds the fastest step took: the computer may be busy, so one of them says nothing.
async fn go(s: &Site, path: &str, want: &str) -> f64 {
    go_on(Agent::open(&s.url("app", path)).await, path, want).await
}

async fn go_on(mut a: Agent, path: &str, want: &str) -> f64 {
    let mut fastest = f64::MAX;
    let go = a.find("button \"Go\"");
    for turn in 0..3 {
        let start = Instant::now();
        let said = a.act(json!([{ "action": "click", "ref": go }])).await;
        fastest = fastest.min(start.elapsed().as_secs_f64());
        assert!(said.contains(&format!("{want} {turn}")), "{path}: {said}");
    }
    a.close().await;
    fastest
}

fn page(script: &str) -> Response {
    html(&format!(
        "<button onclick=go()>Go</button><p id=out>-</p><script>
        let n = 0;
        const say = (t) => out.textContent = t + ' ' + n++;
        const later = (ms, f) => setTimeout(f, ms);
        {script}</script>"
    ))
}

/// One letter per 40 ms.
const TIMERS: &str = "const go = () => {
    out.textContent = '';
    const step = (i) => later(40, () => i < 4 ? (out.append('.'), step(i + 1)) : say('four steps'));
    step(0);
}";
const TIMER: &str = "const go = () => later(25, () => say('a timer'))";
const FETCHES: &str = "const go = async () => {
    for (let i = 0; i < 3; i++) await (await fetch('/api/' + i + '?' + Math.random())).text();
    later(30, () => say('three answers'));
}";
const WORKER: &str = "const w = new Worker(URL.createObjectURL(new Blob([
    'onmessage = () => { setTimeout(() => postMessage(1), 10) }'])));
    w.onmessage = () => say('a worker');
    const go = () => { out.textContent = 'working'; w.postMessage(1); }";
const COMPUTING: &str = "const w = new Worker(URL.createObjectURL(new Blob([
    'onmessage = () => { const t = Date.now(); while (Date.now() - t < 400); postMessage(1); }'])));
    w.onmessage = () => say('a computing worker');
    const go = () => { out.textContent = 'working'; w.postMessage(1); }";
const SHARED: &str = "const go = () => {
    out.textContent = 'working';
    const w = new SharedWorker('/shared.js?' + Math.random());
    w.port.onmessage = () => say('a shared worker');
    w.port.postMessage(1);
}";
const STORE: &str = "let db;
    const open = indexedDB.open('notes', 1);
    open.onupgradeneeded = () => open.result.createObjectStore('notes');
    open.onsuccess = () => db = open.result;
    const go = () => {
        out.textContent = 'saving';
        let left = 5;
        const put = () => {
            const t = db.transaction('notes', 'readwrite');
            t.objectStore('notes').put(left, 'left');
            t.oncomplete = () => --left ? put() : say('saved');
        };
        put();
    }";
/// The database is not there before the click.
const FIRST_STORE: &str = "const go = () => {
        out.textContent = 'saving';
        const open = indexedDB.open('later', 1);
        open.onupgradeneeded = () => open.result.createObjectStore('notes');
        open.onsuccess = () => {
            const db = open.result;
            let left = 5;
            const put = () => {
                const t = db.transaction('notes', 'readwrite');
                t.objectStore('notes').put(left, 'left');
                t.oncomplete = () => --left ? put() : say('saved');
            };
            put();
        };
    }";
/// Making the database takes long, and begins as many milliseconds after the click as the address
/// says, when the page already looked still. Whoever asks for the names of all databases before that
/// is told of none.
const LATE_STORE: &str = "const go = () => {
        out.textContent = 'saving';
        later(+location.search.slice(1), () => {
            const open = indexedDB.open('later' + n, 1);
            open.onupgradeneeded = () => {
                const notes = open.result.createObjectStore('notes');
                for (let i = 0; i < 40; i++) notes.put('x'.repeat(1e6), i);
            };
            open.onsuccess = () => {
                const t = open.result.transaction('notes', 'readwrite');
                t.objectStore('notes').put(1, 'last');
                t.oncomplete = () => say('saved');
            };
        });
    }";
/// Something turns while a slow answer is awaited.
const SPINNER: &str = "const go = () => {
    out.textContent = 'loading';
    const turns = setInterval(() => out.dataset.turn = Math.random(), 20);
    later(25, async () => {
        await (await fetch('/slow?' + Math.random())).text();
        clearInterval(turns);
        say('a slow answer');
    });
}";
const DIGEST: &str = "const go = async () => {
    out.textContent = 'hashing';
    let d = new Uint8Array(1e6);
    for (let i = 0; i < 5; i++) await crypto.subtle.digest('SHA-512', d);
    say('a digest');
}";
const FRAMES: &str = "const go = () => {
    let i = 0;
    const f = () => {
        out.textContent = i;
        ++i < 8 ? requestAnimationFrame(f) : say('eight frames');
    };
    f();
}";
/// Drawing takes much longer than anything else, as it does on a slow computer. Between two frames
/// the page has nothing to do. How much there is to draw for that differs a lot between computers,
/// so the page adds to it until its frames are far apart, but not further than they are waited for.
const SLOW_FRAMES: &str = "document.head.insertAdjacentHTML('beforeend', '<style>i { position: fixed; inset: 0; backdrop-filter: blur(40px); pointer-events: none }');
const frame = () => new Promise(requestAnimationFrame);
(async () => {
    let [layers, apart] = [0, 0];
    while (apart < 70 && layers < 400) {
        const more = Math.ceil(layers / 3) || 1;
        document.body.insertAdjacentHTML('beforeend', '<i></i>'.repeat(more));
        layers += more;
        for (let i = 0; i < 3; i++) { out.textContent = 'trying ' + i; await frame(); }
        const from = performance.now();
        for (let i = 0; i < 3; i++) { out.textContent = 'measuring ' + i; await frame(); }
        apart = (performance.now() - from) / 3;
    }
    out.textContent = `slow enough: ${layers} layers, ${Math.round(apart)} ms`;
})();
const go = () => {
    let i = 0;
    const f = () => {
        out.textContent = i;
        ++i < 6 ? requestAnimationFrame(f) : say('six slow frames');
    };
    f();
}";
const SCRIPT: &str = "const go = () => {
    const s = document.createElement('script');
    s.src = '/late.js?' + Math.random();
    document.head.append(s);
}";

async fn late_pages() -> Site {
    site(|r| match r.path.split('?').next().unwrap_or_default() {
        "/timers" => page(TIMERS),
        "/timer" => page(TIMER),
        "/fetches" => page(FETCHES),
        "/worker" => page(WORKER),
        "/computing" => page(COMPUTING),
        "/shared" => page(SHARED),
        "/shared.js" => typed(
            "text/javascript",
            "onconnect = (e) => {
                const p = e.ports[0];
                p.onmessage = async () => { await fetch('/api/s?' + Math.random()); p.postMessage(1); };
            }",
        )
        .delay(40),
        "/store" => page(STORE),
        "/first-store" => page(FIRST_STORE),
        "/late-store" => page(LATE_STORE),
        "/spinner" => page(SPINNER),
        "/slow" => typed("text/plain", "ok").delay(900),
        "/digest" => page(DIGEST),
        "/frames" => page(FRAMES),
        "/slow-frames" => page(SLOW_FRAMES),
        "/script" => page(SCRIPT),
        "/late.js" => typed("text/javascript", "later(35, () => say('a script'))").delay(60),
        _ => typed("text/plain", "ok").delay(40),
    })
    .await
}

#[test]
fn timers_are_waited_for() {
    alone(async {
        let s = late_pages().await;
        tokio::join!(
            go(&s, "/timers", "four steps"),
            go(&s, "/timer", "a timer"),
            go(&s, "/frames", "eight frames"),
        );
    });
}

#[test]
fn slow_frames_are_waited_for() {
    alone(async {
        let s = late_pages().await;
        let mut a = Agent::open(&s.url("app", "/slow-frames")).await;
        a.act(json!([{ "action": "wait", "text": "slow enough", "ms": 20000 }]))
            .await;
        a.page().await;
        go_on(a, "/slow-frames", "six slow frames").await;
    });
}

#[test]
fn a_database_that_is_only_being_made_is_waited_for() {
    alone(async {
        let s = late_pages().await;
        for after in [15, 20, 25, 30, 40] {
            go(&s, &format!("/late-store?{after}"), "saved").await;
        }
    });
}

#[test]
fn requests_and_what_they_lead_to_are_waited_for() {
    alone(async {
        let s = late_pages().await;
        tokio::join!(
            go(&s, "/fetches", "three answers"),
            go(&s, "/script", "a script"),
            go(&s, "/spinner", "a slow answer"),
        );
    });
}

#[test]
fn work_outside_of_the_page_is_waited_for() {
    alone(async {
        let s = late_pages().await;
        tokio::join!(
            go(&s, "/worker", "a worker"),
            go(&s, "/computing", "a computing worker"),
            go(&s, "/store", "saved"),
            go(&s, "/first-store", "saved"),
            go(&s, "/digest", "a digest"),
        );
    });
}

#[test]
fn a_page_is_there_with_everything_it_adds_by_itself() {
    alone(async {
        let s = site(|r| match r.path.split('?').next().unwrap_or_default() {
            "/late" => html(
                "<p id=a>-</p><p id=b>-</p><script>
                setTimeout(() => { a.textContent = 'by a timer'; }, 30);
                fetch('/data').then((r) => r.text()).then((t) => setTimeout(() => {
                    b.textContent = t;
                    const s = document.createElement('script');
                    s.src = '/more.js';
                    document.head.append(s);
                }, 15));
                </script><script async src=/async.js></script><p id=c>-</p><p id=d>-</p>",
            ),
            "/data" => typed("text/plain", "by a request").delay(80),
            "/more.js" => typed("text/javascript", "c.textContent = 'by its script'").delay(80),
            "/async.js" => {
                typed("text/javascript", "d.textContent = 'by an async script'").delay(40)
            }
            _ => html("<p>Start"),
        })
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        for i in 0..4 {
            let url = s.url("app", &format!("/late?{i}"));
            let said = a.act(json!([{ "action": "navigate", "url": url }])).await;
            for want in ["a timer", "a request", "its script", "an async script"] {
                assert!(said.contains(&format!("by {want}")), "{want}: {said}");
            }
        }
        a.close().await;
    });
}

/// Frames of other sites run in processes of their own, and nobody reports the end of the
/// request for their document there.
#[test]
fn frames_of_other_sites_are_there_without_a_long_wait() {
    alone(async {
        let s = site(|r| match r.path.split('?').next().unwrap_or_default() {
            "/frame" => html(
                "<p id=o>-</p><script src=/slow.js></script><script>
                fetch('/data').then((r) => r.text()).then((t) => o.textContent = t);
                </script>",
            )
            .delay(60),
            "/slow.js" => typed("text/javascript", "1").delay(150),
            "/data" => typed("text/plain", "words of the frame").delay(80),
            _ => html(
                "<button onclick=go()>Go</button><script>
                const go = () => {
                    document.querySelector('iframe')?.remove();
                    const f = document.createElement('iframe');
                    f.width = f.height = 300;
                    f.src = location.href.replace('app.', 'other.').replace(/[/]$/, '/frame');
                    document.body.append(f);
                }</script>",
            ),
        })
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let go = a.find("button \"Go\"");
        let mut fastest = f64::MAX;
        for _ in 0..4 {
            let start = Instant::now();
            a.act(json!([{ "action": "click", "ref": go }])).await;
            fastest = fastest.min(start.elapsed().as_secs_f64());
            let page = a.page().await;
            assert!(page.contains("words of the frame"), "{page}");
        }
        assert!(fastest < 0.9 * TIMERS_TAKE, "took {fastest} s");
        a.close().await;
    });
}

/// The script of a worker is asked for by the page, and arrives at the worker.
#[test]
fn workers_with_a_script_of_their_own_are_not_waited_for_in_vain() {
    alone(async {
        let s = site(|r| match r.path.split('?').next().unwrap_or_default() {
            "/worker.js" => typed(
                "text/javascript",
                "importScripts('/part.js?' + Math.random());
                fetch('/data?' + Math.random()).then((r) => r.text()).then((t) => postMessage(t + part));",
            )
            .delay(60),
            "/part.js" => typed("text/javascript", "const part = ' and a part'").delay(60),
            "/data" => typed("text/plain", "words of the worker").delay(80),
            _ => html(
                "<button onclick=go()>Go</button><p id=out>-</p><script>
                let n = 0;
                const go = () => {
                    out.textContent = 'working';
                    const w = new Worker('/worker.js?' + Math.random());
                    w.onmessage = (e) => { out.textContent = e.data + ' ' + n++; w.terminate(); };
                }</script>",
            ),
        })
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let go = a.find("button \"Go\"");
        let mut slow = 0;
        for turn in 0..4 {
            let start = Instant::now();
            let said = a.act(json!([{ "action": "click", "ref": go }])).await;
            // Also when the page stops it while it is being asked.
            slow += u32::from(start.elapsed().as_secs_f64() > 2.0);
            let want = format!("words of the worker and a part {turn}");
            assert!(said.contains(&want), "{said}");
        }
        assert!(slow < 2, "{slow} of 4 steps were slow");
        a.close().await;
    });
}

#[test]
fn a_worker_that_never_stops_holds_up_one_step_only() {
    alone(async {
        let s = site(|_| {
            page(
                "new Worker(URL.createObjectURL(new Blob(['for (;;);'])));
                const go = () => say('clicked')",
            )
        })
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let go = a.find("button \"Go\"");
        let mut slow = 0;
        for turn in 0..4 {
            let start = Instant::now();
            let said = a.act(json!([{ "action": "click", "ref": go }])).await;
            assert!(said.contains(&format!("clicked {turn}")), "{said}");
            slow += u32::from(start.elapsed().as_secs_f64() > 2.0);
        }
        // The first one, if the page was there before its worker.
        assert!(slow < 2, "{slow} of 4 steps were slow");
        a.close().await;
    });
}

#[test]
fn shared_workers_are_waited_for() {
    alone(async {
        let s = late_pages().await;
        let took = go(&s, "/shared", "a shared worker").await;
        assert!(took < 2.0, "took {took} s");
    });
}

/// Nothing goes on, so there is nothing to wait for.
#[test]
fn a_still_page_answers_at_once() {
    alone(async {
        let s = site(|_| html("<button onclick=\"o.textContent=++n\">Go</button><p id=o>-</p><script>let n=0</script>")).await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let go = a.find("button \"Go\"");
        let mut took = Vec::new();
        for _ in 0..15 {
            let start = Instant::now();
            a.act(json!([{ "action": "click", "ref": go }])).await;
            took.push(start.elapsed().as_millis());
        }
        took.sort();
        assert!((took[0] as f64) < 200.0 * TIMERS_TAKE, "{took:?}");
        a.close().await;
    });
}
