//! Choosing by what things are called: options of lists that pages build themselves, and
//! elements that have no ref yet.

mod support;

use serde_json::json;
use support::*;

/// Like Select2: opens on mousedown, its list hangs at the end of the body, options are
/// `treeitem`s that take a mouseup, and a longer list loads the rest once it is scrolled. While
/// it loads, scrolling does nothing. Opened again, it first shows what it had before.
const SELECT2: &str = r#"<script>
let shut = () => {};
function dropdown(id, label, load, group) {
  const box = document.body.appendChild(document.createElement('div'));
  box.innerHTML = `<span>${label}</span> <span role=combobox tabindex=0 aria-haspopup=true aria-expanded=false aria-label="${label}" id=${id} style="display:inline-block;width:200px;border:1px solid"><span class=v>Choose</span></span>`;
  const c = box.querySelector('[role=combobox]');
  let list, had = '';
  const close = () => { had = list?.innerHTML || ''; list?.remove(); list = null; c.setAttribute('aria-expanded', false); c.removeAttribute('aria-owns'); shut = () => {}; };
  c.onmousedown = async () => {
    if (list) return close();
    shut(); shut = close;
    list = document.body.appendChild(document.createElement('ul'));
    list.id = 'list-' + id; list.setAttribute('role', 'tree');
    list.style = 'height:90px;width:200px;overflow-y:auto;margin:0;padding:0;list-style:none';
    c.setAttribute('aria-expanded', true); c.setAttribute('aria-owns', list.id);
    list.innerHTML = had;
    let page = 0, busy = false;
    const more = async () => {
      if (busy || page < 0) return;
      busy = true;
      const wait = list.appendChild(document.createElement('li'));
      wait.setAttribute('role', 'treeitem'); wait.setAttribute('aria-disabled', true); wait.textContent = 'Loading';
      const items = await load(page++);
      if (page === 1) list.replaceChildren(); else wait.remove();
      if (!items.length) page = -1;
      for (const [value, text, off] of items) {
        const li = list.appendChild(document.createElement('li'));
        li.setAttribute('role', 'treeitem'); li.textContent = text; li.style.height = '20px';
        if (off) li.setAttribute('aria-disabled', true);
        else li.onmouseup = () => { c.querySelector('.v').textContent = text; c.dataset.value = value; out.textContent += ` ${id}=${value}`; close(); };
      }
      busy = false;
      if (page > 0) near();
    };
    const near = () => { if (list && list.scrollTop + list.clientHeight > list.scrollHeight - 30) more(); };
    list.onscroll = near;
    await more();
  };
}
</script><p id=out>chosen:</p>"#;

#[test]
fn an_option_of_a_built_list_is_one_step() {
    run(async {
        let body = format!(
            r#"{SELECT2}<script>
            const get = u => fetch(u).then(r => r.json());
            dropdown('subject', 'Subject', async p => p ? [] : [[1, 'Physics'], [2, 'Maths'], [3, 'Biology', true], [4, 'رياضيات']]);
            dropdown('lesson', 'Lesson', p => get('/lessons?p=' + p));
            </script>"#
        );
        let s = site(move |r| {
            let page: Option<usize> = r
                .path
                .strip_prefix("/lessons?p=")
                .map(|p| p.parse().unwrap());
            match page {
                Some(p) if p < 3 => {
                    let all: Vec<_> = (p * 10..p * 10 + 10)
                        // The same text at the end of the list, where nobody has looked yet.
                        .map(|i| {
                            json!([
                                i,
                                if i == 27 {
                                    "Lesson 4".into()
                                } else {
                                    format!("Lesson {i}")
                                }
                            ])
                        })
                        .collect();
                    typed("application/json", json!(all).to_string()).delay(120)
                }
                Some(_) => typed("application/json", "[]").delay(40),
                None => html(&body),
            }
        })
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let (subject, lesson) = (
            a.find(r#"combobox "Subject""#),
            a.find(r#"combobox "Lesson""#),
        );
        let pick = |r: &str, what: &str| json!({ "action": "select", "ref": r, "values": [what] });
        // One after the other, the second from a list that loads.
        a.act(json!([pick(&subject, "maths"), pick(&lesson, "Lesson 23")]))
            .await;
        let t = a.page().await;
        assert!(t.contains("chosen: subject=2 lesson=23"), "{t}");
        // Opened again, it is still loading when one looks.
        for _ in 0..2 {
            a.try_act(json!([pick(&lesson, "Lesson 4")])).await;
            assert!(a.last.contains("AMBIGUOUS"), "{}", a.last);
            assert!(a.last.contains("Escape"), "{}", a.last);
            a.act(json!([pick(&lesson, "Lesson 23")])).await;
        }
        a.act(json!([pick(&subject, "رياضيات")])).await;
        assert!(a.page().await.contains("subject=4"), "{}", a.last);

        // Two of that name, and it says where they are.
        let r = a.try_act(json!([pick(&lesson, "Lesson 4")])).await;
        assert!(r.is_error && a.last.contains("AMBIGUOUS"), "{}", a.last);
        assert!(
            a.last.contains(r#"after "Lesson 3""#) && a.last.contains(r#"after "Lesson 26""#),
            "{}",
            a.last
        );
        assert!(!a.page().await.contains("lesson=4"), "{}", a.last);
        // The list is still open, which must not close it now.
        a.act(json!([{ "action": "select", "ref": lesson, "values": ["Lesson 4"], "nth": 2 }]))
            .await;
        assert!(a.page().await.contains("lesson=27"), "{}", a.last);

        a.try_act(json!([pick(&subject, "Biology")])).await;
        assert!(a.last.contains("ELEMENT_DISABLED"), "{}", a.last);
        a.try_act(json!([pick(&subject, "Math")])).await;
        assert!(a.last.contains("OPTION_NOT_FOUND"), "{}", a.last);
        assert!(
            a.last.contains(r#""Physics""#),
            "says what there is: {}",
            a.last
        );
        a.close().await;
    });
}

#[test]
fn lists_that_draw_only_what_is_in_view_are_read_to_the_end() {
    run(async {
        // Rows are used again for other options, and nothing links the list to its control.
        let s = pages(&[(
            "/",
            r#"<button id=b aria-haspopup=listbox aria-expanded=false onclick="toggle()">Room</button>
            <div id=pop role=listbox hidden style="height:100px;width:200px;overflow-y:auto;position:relative"><div id=all style="height:6000px"></div></div>
            <ul role=listbox aria-label=Other><li role=option>Room 7</li></ul>
            <script>
            const name = i => i === 250 ? 'Room 7' : 'Room ' + i;
            const rows = [...Array(8)].map(() => { const d = all.appendChild(document.createElement('div')); d.setAttribute('role', 'option');
              d.style = 'position:absolute;height:20px;width:180px;top:0'; d.onclick = () => { b.textContent = 'Room: ' + d.textContent; b.dataset.i = d.dataset.i; out.textContent = 'took ' + d.dataset.i; toggle(); }; return d; });
            const draw = () => { const from = Math.min(292, Math.floor(pop.scrollTop / 20)); rows.forEach((d, k) => { d.style.transform = `translateY(${(from + k) * 20}px)`; d.textContent = name(from + k); d.dataset.i = from + k; }); };
            pop.onscroll = () => requestAnimationFrame(draw);
            const toggle = () => { pop.hidden = !pop.hidden; b.setAttribute('aria-expanded', !pop.hidden); if (!pop.hidden) { pop.scrollTop = 2000; draw(); } };
            </script><p id=out></p>"#,
        )])
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let room = a.find(r#"button "Room""#);
        let pick = |what: &str| json!([{ "action": "select", "ref": room, "values": [what] }]);
        a.act(pick("Room 211")).await;
        assert!(a.page().await.contains("took 211"), "{}", a.last);
        a.try_act(pick("Room 7")).await;
        assert!(
            a.last.contains("AMBIGUOUS") && a.last.contains(": 2 have that name"),
            "the one of the other list does not count: {}",
            a.last
        );
        for (nth, took) in [(2, "took 250"), (1, "took 7")] {
            a.act(json!([{ "action": "select", "ref": room, "values": ["Room 7"], "nth": nth }]))
                .await;
            assert!(a.page().await.contains(took), "{}", a.last);
        }
        a.close().await;
    });
}

#[test]
fn trees_fields_and_lists_that_take_several() {
    run(async {
        let s = pages(&[(
            "/",
            r#"<div role=combobox tabindex=0 aria-expanded=false aria-controls=t aria-label=Topic onclick="t.hidden = false; this.setAttribute('aria-expanded', true)"><span id=tv>None</span></div>
            <ul id=t role=tree hidden>
              <li role=treeitem onclick="event.stopPropagation(); tv.textContent = 'Algebra'; t.hidden = true">Algebra
                <ul role=group><li role=treeitem onclick="event.stopPropagation(); tv.textContent = 'Rings'; t.hidden = true">Rings</li><li role=treeitem>Fields</li><li role=treeitem>Groups</li></ul></li></ul>
            <div><div><div><span id=cv></span><input role=combobox aria-expanded=false aria-label=City onmousedown="cl.hidden = false; this.setAttribute('aria-expanded', true)"></div></div>
              <div id=cl hidden><div role=option onclick="cv.textContent = this.textContent; cl.hidden = true">Riyadh</div><div role=option>Jeddah</div></div></div>
            <button aria-haspopup=listbox aria-expanded=false aria-controls=d onclick="d.hidden = !d.hidden">Days</button>
            <ul id=d role=listbox aria-multiselectable=true hidden>
              <li role=option aria-selected=true onclick="flip(this)">Sunday</li><li role=option aria-selected=false onclick="flip(this)">Monday</li><li role=option aria-selected=false onclick="flip(this)">Tuesday</li></ul>
            <button onclick="this.textContent = 'pressed'">Plain</button>
            <div role=combobox tabindex=0 aria-label=Floor aria-expanded=false aria-controls=f onclick="f.hidden = !f.hidden">Room 12</div><ul id=f role=listbox hidden><li role=option>Room 1</li></ul>
            <div><label for=mt>Maths teacher</label><input id=mt role=combobox aria-expanded=false aria-controls=ml onmousedown="ml.hidden = !ml.hidden"></div><ul id=ml role=listbox hidden><li role=option>Maths</li></ul>
            <div role=combobox tabindex=0 aria-label=Team aria-expanded=false aria-controls=tl onclick="tl.hidden = !tl.hidden"><span id=team>team</span></div>
            <ul id=tl role=listbox aria-multiselectable=true hidden><li role=option onclick="add(this)">Ada</li><li role=option onclick="add(this)">Bob</li><li role=option onclick="add(this)">Cid</li></ul>
            <p id=o></p><script>
            // Names given with aria-label hide what a control shows.
            new MutationObserver(() => { const t = 'topic ' + tv.textContent + ', city ' + cv.textContent + ', ' + team.textContent; if (o.textContent !== t) o.textContent = t; }).observe(document.body, { subtree: true, childList: true, attributes: true });
            const add = o => { team.textContent += ' ' + o.textContent; tl.hidden = true; };
            const flip = o => o.setAttribute('aria-selected', o.getAttribute('aria-selected') !== 'true')</script>"#,
        )])
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let (topic, city, days, plain) = (
            a.find(r#"combobox "Topic""#),
            a.find(r#"combobox "City""#),
            a.find(r#"button "Days""#),
            a.find(r#"button "Plain""#),
        );
        let pick = |r: &str, v: &[&str]| json!({ "action": "select", "ref": r, "values": v });
        // The middle of an item that holds others is one of those.
        a.act(json!([pick(&topic, &["Algebra"])])).await;
        assert!(a.page().await.contains("topic Algebra"), "{}", a.last);
        a.act(json!([pick(&topic, &["Rings"]), pick(&city, &["Riyadh"])]))
            .await;
        let t = a.page().await;
        assert!(t.contains("topic Rings, city Riyadh"), "{t}");
        // What is on stays on.
        a.act(json!([pick(&days, &["Sunday", "Tuesday"])])).await;
        let t = a.page().await;
        for (day, on) in [("Sunday", true), ("Monday", false), ("Tuesday", true)] {
            assert_eq!(t.contains(&format!("{day:?} selected")), on, "{t}");
        }
        // City still says that it is open, and the only list to be seen is that of the days.
        a.act(json!([pick(&city, &["Riyadh"])])).await;
        // An option that does nothing is not taken for chosen.
        a.try_act(json!([pick(&city, &["Jeddah"])])).await;
        assert!(a.last.contains("INVALID_VALUE"), "{}", a.last);
        a.try_act(json!([pick(&city, &["Riyadh", "Jeddah"])])).await;
        assert!(a.last.contains("INVALID_VALUE"), "{}", a.last);
        // A name inside another, or in a label, is no sign that it was chosen.
        a.page().await;
        let (floor, topics) = (
            a.find(r#"combobox "Floor""#),
            a.find(r#"combobox "Maths teacher""#),
        );
        for (r, what) in [(&floor, "Room 1"), (&topics, "Maths")] {
            a.try_act(json!([pick(r, &[what])])).await;
            assert!(a.last.contains("INVALID_VALUE"), "{what}: {}", a.last);
        }
        // One that closes after each choice is opened again.
        a.page().await;
        let team = a.find(r#"combobox "Team""#);
        a.act(json!([pick(&team, &["Ada", "Bob"])])).await;
        assert!(a.page().await.contains("team Ada Bob"), "{}", a.last);
        a.try_act(json!([pick(&team, &["Cid", "Zed"])])).await;
        assert!(
            a.last.contains("OPTION_NOT_FOUND") && a.last.contains("the first 1 of the values"),
            "{}",
            a.last
        );
        // Nothing is clicked that does not claim to open a list.
        a.try_act(json!([pick(&plain, &["x"])])).await;
        assert!(a.last.contains("NOT_A_SELECT"), "{}", a.last);
        assert!(!a.page().await.contains("pressed"), "{}", a.last);
        a.close().await;
    });
}

#[test]
fn native_lists_do_not_guess_between_equal_names() {
    run(async {
        let s = pages(&[(
            "/",
            r#"<select aria-label=Plan onchange="o.textContent = 'got ' + value"><option value=0>None<optgroup label=Old><option value=a>Pro</optgroup><optgroup label=New><option value=b>Pro<option value=c disabled>Free</optgroup><option value=us>United States<option value=ca>Canada<option value=us>United States</select><p id=o></p>"#,
        )])
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let plan = a.find(r#"select "Plan""#);
        let pick = |v: &str| json!([{ "action": "select", "ref": plan, "values": [v] }]);
        a.try_act(pick("Pro")).await;
        assert!(
            a.last.contains("AMBIGUOUS") && a.last.contains("New, value"),
            "{}",
            a.last
        );
        a.act(pick("b")).await;
        assert!(a.page().await.contains("got b"), "{}", a.last);
        a.act(json!([{ "action": "select", "ref": plan, "values": ["pro"], "nth": 1 }]))
            .await;
        assert!(a.page().await.contains("got a"), "{}", a.last);
        a.try_act(json!([{ "action": "select", "ref": plan, "values": ["pro"], "nth": 3 }]))
            .await;
        assert!(a.last.contains("nth is 3, but only 2"), "{}", a.last);
        // The same one twice is no choice.
        a.act(pick("United States")).await;
        assert!(a.page().await.contains("got us"), "{}", a.last);
        a.try_act(pick("Free")).await;
        assert!(a.last.contains("ELEMENT_DISABLED"), "{}", a.last);
        a.close().await;
    });
}

#[test]
fn a_click_can_name_what_an_earlier_step_brings() {
    run(async {
        let s = site(|r| {
            let port = r.host.rsplit(':').next().unwrap().to_string();
            match r.path.as_str() {
                "/inner" => html("<button onclick=\"this.textContent = 'Inner done'\">Inside</button>"),
                _ => html(&format!(
                    r#"<button onclick="setTimeout(() => dlg.hidden = false, 300)">Add lesson</button>
                    <div id=dlg role=dialog aria-label=New hidden><button onclick="o.textContent = 'saved'; dlg.hidden = true">Save</button><button disabled>Later</button></div>
                    <table><tr><td>Ada</td><td><button onclick="o.textContent = 'ada'">Edit</button></td></tr>
                    <tr><td>Bob</td><td><button onclick="o.textContent = 'bob'">Edit</button></td></tr></table>
                    <button style="display:none">Hidden</button><p>Words</p>
                    <div style="cursor:pointer" onclick="o.textContent = 'card'"><button>Card</button></div>
                    <p id=o></p><iframe src="http://other.localhost:{port}/inner" width=300 height=100></iframe>"#
                )),
            }
        })
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let click = |name: &str| json!({ "action": "click", "name": name });
        a.act(json!([click("Add lesson"), click("Save")])).await;
        assert!(a.page().await.contains("saved"), "{}", a.last);
        a.act(json!([click("inside"), click("Card")])).await;
        let t = a.page().await;
        assert!(t.contains("Inner done") && t.contains("card"), "{t}");

        a.try_act(json!([click("Edit")])).await;
        assert!(a.last.contains("AMBIGUOUS: 2 have"), "{}", a.last);
        assert!(
            a.last.contains("(Ada Edit)") && a.last.contains("(Bob Edit)"),
            "{}",
            a.last
        );
        a.act(json!([{ "action": "click", "name": "Edit", "nth": 2 }]))
            .await;
        assert!(a.page().await.contains("bob"), "{}", a.last);

        for (name, code) in [
            ("Hidden", "ELEMENT_NOT_FOUND"),
            ("Words", "ELEMENT_NOT_FOUND"),
            ("Add", "ELEMENT_NOT_FOUND"),
        ] {
            a.try_act(json!([click(name)])).await;
            assert!(a.last.contains(code), "{name}: {}", a.last);
        }
        assert!(
            a.last
                .contains(r#"Similar ones are: 1. button "Add lesson""#),
            "{}",
            a.last
        );
        a.page().await;
        let r = a.find(r#"button "Edit""#);
        for bad in [
            json!({ "action": "click", "name": "Edit", "ref": r }),
            json!({ "action": "click", "ref": r, "nth": 1 }),
            json!({ "action": "click", "name": "Edit", "nth": 0 }),
            json!({ "action": "hover", "name": "Edit" }),
            json!({ "action": "click", "name": " " }),
        ] {
            a.try_act(json!([bad])).await;
            assert!(a.last.contains("BAD_REQUEST"), "{bad}: {}", a.last);
        }
        a.close().await;
    });
}

#[test]
fn what_comes_late_is_waited_for() {
    run(async {
        let s = pages(&[
            (
                "/list",
                // Asks for more only a while after it was moved.
                r#"<button id=b aria-haspopup=listbox aria-expanded=false aria-controls=l onclick="l.hidden = false">Lesson</button>
                <div id=l role=listbox hidden style="height:100px;overflow-y:auto"></div><p id=o></p><script>
                let n = 0, t;
                const more = () => { for (let i = 0; i < 10 && n < 30; i++, n++) { const d = l.appendChild(document.createElement('div')); d.setAttribute('role', 'option'); d.dataset.n = n; d.textContent = 'Lesson ' + (n === 27 ? 4 : n); d.onclick = () => { b.textContent = d.textContent; o.textContent = 'took ' + d.dataset.n; l.hidden = true; }; } };
                more();
                l.onscroll = () => { clearTimeout(t); t = setTimeout(() => { if (l.scrollTop + 110 > l.scrollHeight) more(); }, 200); };
                </script>"#,
            ),
            (
                "/dialog",
                r#"<button onclick="setTimeout(() => dlg.hidden = false, +ms.value)">Add</button><input id=ms aria-label=Delay value=400>
                <button onclick="o.textContent = 'page saved'">Save</button>
                <div id=dlg role=dialog hidden><button onclick="o.textContent = 'dialog saved'">Save</button></div><p id=o></p>"#,
            ),
            (
                "/tree",
                r#"<style>i{display:inline-block;width:16px;height:16px;background:red}</style><p id=o></p>
                <ul role=tree><li role=treeitem aria-label=Folder onclick="o.textContent = 'folder'"><i></i><ul role=group><li role=treeitem onclick="event.stopPropagation(); o.textContent = 'file'">One</li><li role=treeitem onclick="event.stopPropagation(); o.textContent = 'file'">Two</li><li role=treeitem onclick="event.stopPropagation(); o.textContent = 'file'">Three</li></ul></li></ul>"#,
            ),
        ])
        .await;
        let mut a = Agent::open(&s.url("app", "/list")).await;
        let lesson = a.find(r#"button "Lesson""#);
        a.try_act(json!([{ "action": "select", "ref": lesson, "values": ["Lesson 4"] }]))
            .await;
        assert!(a.last.contains("AMBIGUOUS"), "{}", a.last);
        a.act(json!([{ "action": "select", "ref": lesson, "values": ["Lesson 4"], "nth": 2 }]))
            .await;
        assert!(a.page().await.contains("took 27"), "{}", a.last);

        // The Save of the page is not the one that Add brings.
        a.act(json!([{ "action": "navigate", "url": s.url("app", "/dialog") }]))
            .await;
        let both =
            json!([{ "action": "click", "name": "Add" }, { "action": "click", "name": "Save" }]);
        a.try_act(both.clone()).await;
        assert!(a.last.contains("AMBIGUOUS"), "{}", a.last);
        assert!(!a.page().await.contains("saved"), "{}", a.last);
        // If none comes, it is said which one was taken.
        a.act(json!([{ "action": "reload" }])).await;
        let delay = a.find(r#"textbox "Delay""#);
        a.act(json!([{ "action": "type", "ref": delay, "text": "99999" }]))
            .await;
        a.act(both).await;
        assert!(a.last.contains("already there"), "{}", a.last);
        assert!(a.page().await.contains("page saved"), "{}", a.last);

        a.act(json!([{ "action": "navigate", "url": s.url("app", "/tree") }]))
            .await;
        let folder = a.find(r#"treeitem "Folder""#);
        a.act(json!([{ "action": "click", "ref": folder }])).await;
        assert!(a.page().await.contains("folder"), "{}", a.last);
        a.close().await;
    });
}

#[test]
fn lists_of_every_make() {
    run(async {
        // `took` tells which one it was, by its place in the list.
        const HEAD: &str = r#"<p id=o></p><script>
            const took = (i, name) => { o.textContent = 'took ' + i; b.textContent = name; l.hidden = true; };
            const row = (i, name) => { const d = l.appendChild(document.createElement('div')); d.setAttribute('role', 'option'); d.textContent = name; d.style.height = '20px'; d.onclick = () => took(i, name); return d; };
            </script><button id=b aria-haspopup=listbox aria-controls=l onclick="l.hidden = false; window.opened?.()">Pick</button>"#;
        const BOX: &str = r#"<div id=l role=listbox hidden style="height:100px;width:200px;overflow-y:auto;position:relative"></div>"#;
        let page = |rest: &str| format!("{HEAD}{rest}");
        // All rows are there, but only those in view are shown.
        let hides = page(&format!(
            r#"{BOX}<script>const all = [...Array(100)].map((_, i) => {{ const d = row(i, i === 50 ? 'Dup' : i ? 'Row ' + i : 'Dup'); d.style.cssText += 'position:absolute;top:' + i * 20 + 'px'; return d; }});
            const end = l.appendChild(document.createElement('div')); end.style.height = '2000px';
            l.onscroll = window.opened = () => all.forEach((d, i) => d.style.visibility = Math.abs(i * 20 - l.scrollTop) < 140 ? '' : 'hidden');</script>"#
        ));
        // Few rows, used in turn, so that later ones stand first in the document. Those at the
        // top and at the end have the same names.
        let turns = page(&format!(
            r#"{BOX}<script>const name = i => ({{ 18: 'Target', 21: 'Target', 50: 'Special' }})[i] || (i < 10 || i > 88 ? 'Free' : 'Row ' + i);
            const end = l.appendChild(document.createElement('div')); end.style.height = '2000px';
            const pool = [...Array(10)].map(() => {{ const d = row(0, ''); d.style.cssText += 'position:absolute;top:0'; return d; }});
            l.onscroll = window.opened = () => {{ const from = Math.min(90, Math.floor(l.scrollTop / 20)); for (let i = from; i < from + 10; i++) {{ const d = pool[i % 10]; d.textContent = name(i); d.style.transform = `translateY(${{i * 20}}px)`; d.onclick = () => took(i, name(i)); }} }};</script>"#
        ));
        // Its own list is still empty when another one is built anew.
        let empty = page(
            r#"<ul id=l role=listbox hidden></ul><ul id=x role=listbox aria-label=Other><li role=option>Wrong</li></ul>
            <script>x.onclick = () => o.textContent = 'took the wrong one'; window.opened = () => { x.innerHTML = x.innerHTML; };</script>"#,
        );
        let unlinked = empty.replace(" aria-controls=l", "");
        // Grows to the left once a longer one is loaded.
        let right = page(
            r#"<div style="position:relative;height:200px"><div id=l role=listbox hidden style="position:absolute;right:20px;height:100px;overflow-y:auto;white-space:nowrap"></div></div>
            <script>row(0, 'Maths'); for (let i = 1; i < 10; i++) row(i, 'Row ' + i); l.onscroll = () => { l.onscroll = null; row(10, 'A much longer name than all of those that were there before'); };</script>"#,
        );
        // Shut by its height only.
        let folded = page(
            r#"<ul id=l role=listbox style="max-height:0;overflow:hidden;margin:0"></ul>
            <script>row(0, 'One'); row(1, 'Two'); window.opened = () => l.style.maxHeight = '200px';</script>"#,
        );
        let folded_unlinked = folded.replace(" aria-controls=l", "");
        let many_off = page(&format!(
            r#"{BOX}<script>for (let i = 0; i < 53; i++) {{ const d = row(i, 'Slot'); if (i < 51) d.setAttribute('aria-disabled', true); }} for (let i = 53; i < 55; i++) row(i, 'Full').setAttribute('aria-disabled', true); for (let i = 55; i < 115; i++) row(i, 'Same');</script>"#
        ));
        // What was chosen shows only in the menu, which is gone then.
        let radio = r#"<p id=o></p><button aria-haspopup=menu aria-controls=m onclick="m.hidden = false">Pick</button>
            <ul id=m role=menu hidden><li role=menuitemradio onclick="o.textContent = 'took 0'; m.replaceChildren()">Newest</li></ul>"#;
        // The first button in the item only unfolds it.
        let tree = page(
            r#"<ul id=l role=tree hidden><li role=treeitem onclick="took(0, 'Algebra')"><button onclick="event.stopPropagation(); o.textContent = 'took the button'"><svg width=16 height=16></svg></button><span>Algebra</span>
            <ul role=group><li role=treeitem>Rings</li></ul></li></ul>"#,
        );
        for (made, html, want, nth, says) in [
            ("hides", &hides, "Dup", None, "2 have that name"),
            ("hides", &hides, "Dup", Some(2), "took 50"),
            ("turns", &turns, "Target", Some(1), "took 18"),
            ("turns", &turns, "Target", Some(2), "took 21"),
            ("turns", &turns, "Special", None, "took 50"),
            ("empty", &empty, "Wrong", None, "NOT_A_SELECT"),
            ("unlinked", &unlinked, "Wrong", None, "NOT_A_SELECT"),
            ("right", &right, "Maths", None, "took 0"),
            ("folded", &folded, "Two", None, "took 1"),
            ("folded_unlinked", &folded_unlinked, "Two", None, "took 1"),
            ("many_off", &many_off, "Slot", None, "2 have that name"),
            ("many_off", &many_off, "Slot", Some(2), "took 52"),
            ("many_off", &many_off, "Full", None, "ELEMENT_DISABLED"),
            ("many_off", &many_off, "Same", Some(55), "took 109"),
            ("radio", &radio.to_string(), "Newest", None, "took 0"),
            ("tree", &tree, "Algebra", None, "took 0"),
        ] {
            let html = html.clone();
            let s = pages(&[("/", html.as_str())]).await;
            let mut a = Agent::open(&s.url("app", "/")).await;
            let r = a.find("button \"Pick\"");
            a.try_act(json!([{ "action": "select", "ref": r, "values": [want], "nth": nth }]))
                .await;
            let said = a.last.clone();
            let t = a.page().await;
            assert!(
                said.contains(says) || t.contains(says),
                "{made}, {want} {nth:?}: {said}\n{t}"
            );
            assert!(!t.contains("took the"), "{made}: {t}");
            assert_eq!(
                said.contains("FAILED"),
                !says.starts_with("took"),
                "{made}: {said}"
            );
            a.close().await;
        }

        // The second one of a name can come late, too.
        let s = pages(&[(
            "/",
            r#"<button onclick="setTimeout(() => d.hidden = false, 400)">Open</button><button>Edit</button>
            <div id=d role=dialog hidden><button onclick="o.textContent = 'second'">Edit</button></div><p id=o></p>"#,
        )])
        .await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        a.act(json!([{ "action": "click", "name": "Open" }, { "action": "click", "name": "Edit", "nth": 2 }]))
            .await;
        assert!(a.page().await.contains("second"), "{}", a.last);
        a.close().await;
    });
}

/// Not a test: how long one choice takes, compared with opening the list by hand and going
/// down it with the arrow keys. `cargo test --release --test choose -- --ignored --nocapture`
#[test]
#[ignore]
fn measure() {
    run(async {
        let body = format!(
            r#"{SELECT2}<script>
            dropdown('a', 'Subject', async p => p ? [] : [...Array(40)].map((_, i) => [i, 'Subject ' + i]));
            // The keys of the real thing: arrows move the mark, Enter takes it.
            document.querySelector('#a').onkeydown = e => {{
              const all = [...document.querySelectorAll('[role=treeitem]')]; let i = all.findIndex(x => x.ariaSelected === 'true');
              if (e.key === 'ArrowDown') {{ all[i]?.setAttribute('aria-selected', false); all[i + 1].setAttribute('aria-selected', true); all[i + 1].scrollIntoView({{ block: 'nearest' }}); }}
              if (e.key === 'Enter' && i >= 0) all[i].onmouseup();
            }};
            </script>"#
        );
        let s = site(move |_| html(&body)).await;
        let mut a = Agent::open(&s.url("app", "/")).await;
        let r = a.find(r#"combobox "Subject""#);
        let (mut by_keys, mut by_text) = (vec![], vec![]);
        for _ in 0..5 {
            // As many as in the real case: six arrows for each choice.
            let mut steps = vec![json!({ "action": "click", "ref": r })];
            steps.extend((0..6).map(|_| json!({ "action": "press", "key": "ArrowDown" })));
            steps.push(json!({ "action": "press", "key": "Enter" }));
            let t = std::time::Instant::now();
            a.act(json!(steps)).await;
            by_keys.push(t.elapsed().as_millis());
            assert!(a.page().await.contains("a=5"), "{}", a.last);
            let t = std::time::Instant::now();
            a.act(json!([{ "action": "select", "ref": r, "values": ["Subject 5"] }]))
                .await;
            by_text.push(t.elapsed().as_millis());
        }
        println!("keys {by_keys:?} ms, by text {by_text:?} ms");
        a.close().await;
    });
}
