//! Choosing by what things are called: options of lists that pages build themselves, and
//! elements that have no ref yet.

mod support;

use serde_json::json;
use support::*;

/// Like Select2: opens on mousedown, its list hangs at the end of the body, options are
/// `treeitem`s that take a mouseup, and a longer list loads the rest once it is scrolled.
const SELECT2: &str = r#"<script>
let shut = () => {};
function dropdown(id, label, load, group) {
  const box = document.body.appendChild(document.createElement('div'));
  box.innerHTML = `<span>${label}</span> <span role=combobox tabindex=0 aria-haspopup=true aria-expanded=false aria-label="${label}" id=${id} style="display:inline-block;width:200px;border:1px solid"><span class=v>Choose</span></span>`;
  const c = box.querySelector('[role=combobox]');
  let list;
  const close = () => { list?.remove(); list = null; c.setAttribute('aria-expanded', false); c.removeAttribute('aria-owns'); shut = () => {}; };
  c.onmousedown = async () => {
    if (list) return close();
    shut(); shut = close;
    list = document.body.appendChild(document.createElement('ul'));
    list.id = 'list-' + id; list.setAttribute('role', 'tree');
    list.style = 'height:90px;width:200px;overflow-y:auto;margin:0;padding:0;list-style:none';
    c.setAttribute('aria-expanded', true); c.setAttribute('aria-owns', list.id);
    let page = 0, busy = false;
    const more = async () => {
      if (busy || page < 0) return;
      busy = true;
      const wait = list.appendChild(document.createElement('li'));
      wait.setAttribute('role', 'treeitem'); wait.setAttribute('aria-disabled', true); wait.textContent = 'Loading';
      const items = await load(page++);
      wait.remove();
      if (!items.length) page = -1;
      for (const [value, text, off] of items) {
        const li = list.appendChild(document.createElement('li'));
        li.setAttribute('role', 'treeitem'); li.textContent = text; li.style.height = '20px';
        if (off) li.setAttribute('aria-disabled', true);
        else li.onmouseup = () => { c.querySelector('.v').textContent = text; c.dataset.value = value; out.textContent += ` ${id}=${value}`; close(); };
      }
      busy = false;
    };
    list.onscroll = () => { if (list && list.scrollTop + list.clientHeight > list.scrollHeight - 30) more(); };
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
            <p id=o></p><script>
            // Names given with aria-label hide what a control shows.
            new MutationObserver(() => { const t = 'topic ' + tv.textContent + ', city ' + cv.textContent; if (o.textContent !== t) o.textContent = t; }).observe(document.body, { subtree: true, childList: true, attributes: true });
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
            r#"<select aria-label=Plan onchange="o.textContent = 'got ' + value"><option value=0>None<optgroup label=Old><option value=a>Pro</optgroup><optgroup label=New><option value=b>Pro<option value=c disabled>Free</optgroup></select><p id=o></p>"#,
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
