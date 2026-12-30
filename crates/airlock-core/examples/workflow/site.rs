//! Made-up sites that behave like the public ones in `live.rs`: a server with a fixed
//! delay, pages of realistic size, scripts that take time, content that comes late,
//! tickers and polling. Nothing here is random, so two runs do the same work.

use std::fmt::Write;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// How long the server thinks, which stands for the network too.
const DOCUMENT: u64 = 120;
const ASSET: u64 = 50;
const API: u64 = 90;

pub const HOSTS: &[&str] = &[
    "wiki.localhost",
    "repo.localhost",
    "shop.localhost",
    "blog.localhost",
    "docs.localhost",
    "cdn.localhost",
    "talk.localhost",
];

struct Reply {
    status: u16,
    mime: &'static str,
    body: String,
    delay: u64,
    /// Assets have a version in their name and stay in the browser's memory.
    lasting: bool,
}

fn document(title: &str, css: &str, body: &str, port: u16) -> Reply {
    // Every page has pictures (left out by default), a stylesheet and a script that
    // block it, one that comes later, and one from somebody else's server.
    let body = format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><title>{title}</title>\
         <link rel=stylesheet href=/static/{css}.css><script src=/static/base.js></script>\
         <script defer src=/static/site.js></script>\
         <script async src=http://cdn.localhost:{port}/widget.js></script></head>\
         <body><header><a href=/>Home</a> <a href=/about>About</a> <img src=/static/logo.png alt=Logo></header>{body}\
         <footer><p>Footer of {title}</p><a href=/terms>Terms</a> <a href=/privacy>Privacy</a></footer></body></html>"
    );
    Reply {
        status: 200,
        mime: "text/html; charset=utf-8",
        body,
        delay: DOCUMENT,
        lasting: false,
    }
}

fn json(body: String) -> Reply {
    Reply {
        status: 200,
        mime: "application/json",
        body,
        delay: API,
        lasting: false,
    }
}

fn asset(mime: &'static str, body: String) -> Reply {
    Reply {
        status: 200,
        mime,
        body,
        delay: ASSET,
        lasting: true,
    }
}

fn words(seed: usize, n: usize) -> String {
    const W: &[&str] = &[
        "system", "memory", "language", "compiler", "history", "garden", "river", "engine",
        "market", "paper", "signal", "theory", "winter", "stone", "bridge", "number", "letter",
        "island", "copper", "window",
    ];
    let mut s = String::new();
    for i in 0..n {
        let k = (seed * 7 + i * 13 + i * i) % W.len();
        if i > 0 {
            s.push(' ');
        }
        s.push_str(W[k]);
    }
    s
}

fn article(name: &str) -> String {
    let mut s = format!("<main><h1>{name}</h1><nav aria-label=Contents><ul>");
    for i in 0..40 {
        let _ = write!(s, "<li><a href=#s{i}>Section {i}</a></li>");
    }
    s.push_str("</ul></nav>");
    for i in 0..40 {
        let _ = write!(s, "<section id=s{i}><h2>Section {i} of {name}</h2>");
        for p in 0..5 {
            let _ = write!(s, "<p>{} ", words(i * 5 + p, 25));
            for l in 0..6 {
                let w = words(i + p + l, 2);
                let _ = write!(
                    s,
                    "<a href=\"/wiki/{}\">{w}</a> and {} ",
                    w.replace(' ', "_"),
                    words(l, 4)
                );
            }
            s.push_str("<sup><a href=#ref>[1]</a></sup></p>");
        }
        s.push_str("<img src=/static/figure.png alt=Figure></section>");
    }
    let _ = write!(
        s,
        "<p>See also <a href=/wiki/Second_article>Second article</a> and <a href=/wiki/Third_article>Third article</a>.</p></main>"
    );
    s
}

/// A search field that suggests while one types, as encyclopedias and shops have.
const SEARCH: &str = r#"<form role=search action=/search><input type=search name=q aria-label="Search the site" autocomplete=off
 oninput="clearTimeout(window.t); t=setTimeout(async()=>{const r=await fetch('/api/suggest?q='+encodeURIComponent(this.value)); hints.innerHTML=(await r.json()).map(x=>'<li>'+x+'</li>').join('')},30)">
 <button>Go</button><ul id=hints></ul></form>"#;

fn results(q: &str, path: &str) -> String {
    let mut s = format!("{SEARCH}<main><h1>Results for {q}</h1><ol>");
    for i in 0..30 {
        let _ = write!(
            s,
            "<li><a href=\"{path}{i}\">Result {i} about {q}</a><p>{}</p></li>",
            words(i, 20)
        );
    }
    s + "</ol></main>"
}

fn wiki(path: &str, query: &str) -> Option<String> {
    Some(match path {
        "/" => format!(
            "{SEARCH}<main><h1>Free encyclopedia</h1><p>{}</p><a href=/wiki/First_article>First article</a></main>",
            words(1, 80)
        ),
        "/search" => results(query, "/wiki/Found_"),
        p => {
            let name = p.strip_prefix("/wiki/")?.replace('_', " ");
            format!("{SEARCH}{}", article(&name))
        }
    })
}

fn repo(path: &str, query: &str) -> Option<String> {
    let tabs = "<nav aria-label=Repository><a href=/tool>Code</a> <a href=/tool/issues>Issues</a> <a href=/tool/releases>Releases</a></nav>";
    Some(match path {
        "/tool" => {
            let mut s = format!("{tabs}<main><h1>acme / tool</h1><button aria-expanded=false onclick=\"this.setAttribute('aria-expanded','true'); branches.hidden=false; fetch('/api/branches').then(r=>r.json()).then(b=>branches.innerHTML=b.map(x=>'<li>'+x+'</li>').join(''))\">Switch branches</button><ul id=branches hidden><li>loading</li></ul><table>");
            for i in 0..40 {
                let _ = write!(s, "<tr><td><a href=/tool/blob/file{i}.rs>file{i}.rs</a></td><td data-commit={i}></td><td>{i} days ago</td></tr>");
            }
            let _ = write!(s, "</table><article><h2>Read me</h2><p>{}</p><pre>cargo install tool</pre></article></main>", words(3, 200));
            // The table is filled in later, from two requests that depend on each other.
            s + "<script>fetch('/api/tree').then(r=>r.json()).then(t=>fetch('/api/commits?tree='+t.id)).then(r=>r.json()).then(c=>document.querySelectorAll('[data-commit]').forEach((td,i)=>td.textContent=c[i]))</script>"
        }
        "/tool/issues" => {
            let mut s = format!("{tabs}<main><h1>Issues</h1><form action=/tool/issues><input name=q aria-label=\"Filter issues\" value=\"{query}\"><button>Filter</button></form><ul>");
            for i in 0..50 {
                let _ = write!(s, "<li><a href=/tool/issues/{i}>Issue {i}: {}{query}</a> <span>opened by user{i}</span></li>", words(i, 6));
            }
            s + "</ul></main>"
        }
        "/tool/releases" => format!("{tabs}<main><h1>Releases</h1>{}</main>", (0..15).map(|i| format!("<section><h2>Version 1.{i}</h2><p>{}</p><details><summary>Assets {i}</summary><ul><li>tool-{i}.zip</li></ul></details></section>", words(i, 60))).collect::<String>()),
        p if p.starts_with("/tool/issues/") => format!("{tabs}<main><h1>Issue {}</h1>{}<textarea aria-label=Comment></textarea></main>", &p[13..], (0..12).map(|i| format!("<article><h3>user{i} commented</h3><p>{}</p></article>", words(i, 50))).collect::<String>()),
        p => {
            let file = p.strip_prefix("/tool/blob/")?;
            format!("{tabs}<main><h1>{file}</h1><table>{}</table></main>", (0..300).map(|i| format!("<tr><td>{i}</td><td><code>let {} = {i};</code></td></tr>", words(i, 1))).collect::<String>())
        }
    })
}

fn shop(path: &str, query: &str) -> Option<String> {
    // Shops never stand still.
    let ticker = "<div id=banner>Free shipping</div><button id=cart>Cart (0)</button><script>let n=0;setInterval(()=>{banner.textContent=['Free shipping','Sale','New in'][n++%3]},900);setInterval(()=>fetch('/api/stock?'+n).then(r=>r.json()),700)</script>";
    let list = "<ul id=list></ul><button id=more onclick=load()>Load more</button><script>let page=0;async function load(){const r=await(await fetch('/api/products?page='+page+++'&sort='+sort.value+'&q='+document.body.dataset.q)).json();list.insertAdjacentHTML('beforeend',r.items.map(p=>'<li><a href=/p/'+p.id+'><h3>'+p.name+'</h3></a><span>$'+p.price+'</span><button onclick=\"add('+p.id+',this)\">Add '+p.name+'</button></li>').join(''))}\
        async function add(id,b){b.textContent='Adding';const c=await(await fetch('/api/cart?add='+id)).json();cart.textContent='Cart ('+c.count+')';setTimeout(()=>b.textContent='Added',20)}\
        load()</script>";
    let sort = "<select id=sort aria-label=Sort onchange=\"page=0;list.innerHTML='';load()\"><option value=rank>Best<option value=price>Price<option value=name>Name</select>";
    Some(match path {
        "/" => format!(
            "{ticker}{SEARCH}<main><h1>Shop</h1><script>document.body.dataset.q=''</script>{sort}{list}</main>"
        ),
        "/search" => format!(
            "{ticker}{SEARCH}<main><h1>Results for {query}</h1><script>document.body.dataset.q={query:?}</script>{sort}{list}</main>"
        ),
        p => {
            let id = p.strip_prefix("/p/")?;
            format!(
                "{ticker}<main><h1>Product {id}</h1><p>{}</p><fieldset><legend>Size</legend><label><input type=radio name=s> Small</label><label><input type=radio name=s> Large</label></fieldset>\
                <button onclick=\"fetch('/api/cart?add={id}').then(r=>r.json()).then(c=>cart.textContent='Cart ('+c.count+')')\">Add to cart</button><section id=reviews>Loading reviews</section></main>\
                <script>fetch('/api/reviews?p={id}').then(r=>r.json()).then(r=>reviews.innerHTML='<h2>Reviews</h2>'+r.map(x=>'<p>'+x+'</p>').join(''))</script>",
                words(id.len(), 60)
            )
        }
    })
}

fn blog(path: &str, port: u16) -> Option<String> {
    Some(match path {
        "/" => format!(
            "<main><h1>Blog</h1>{}<a href=/page/2>Older posts</a></main>",
            (0..20)
                .map(|i| format!(
                    "<article><h2><a href=/post/{i}>Post number {i}</a></h2><p>{}</p></article>",
                    words(i, 60)
                ))
                .collect::<String>()
        ),
        "/page/2" => format!(
            "<main><h1>Older posts</h1>{}</main>",
            (20..40)
                .map(|i| format!(
                    "<article><h2><a href=/post/{i}>Post number {i}</a></h2><p>{}</p></article>",
                    words(i, 60)
                ))
                .collect::<String>()
        ),
        p => {
            let id: usize = p.strip_prefix("/post/")?.parse().ok()?;
            format!(
                "<main><h1>Post number {id}</h1>{}<iframe title=Comments src=http://talk.localhost:{port}/thread/{id} width=600 height=300></iframe></main>",
                (0..25)
                    .map(|i| format!("<p>{}</p>", words(i + id, 70)))
                    .collect::<String>()
            )
        }
    })
}

fn docs(path: &str, query: &str) -> Option<String> {
    let nav: String = (0..80)
        .map(|i| format!("<li><a href=/guide/{i}>Chapter {i}</a></li>"))
        .collect();
    let nav = format!(
        "<nav aria-label=Chapters><ul>{nav}</ul></nav><button onclick=\"document.documentElement.classList.toggle('dark');this.textContent='Light theme'\">Dark theme</button>"
    );
    // The search of a static site: an index, and results made in the page.
    let search = "<form action=/find><input name=q aria-label=\"Search docs\"><button>Search</button></form>";
    Some(match path {
        "/" => format!(
            "{nav}{search}<main><h1>Documentation</h1><p>{}</p></main>",
            words(9, 100)
        ),
        "/find" => format!(
            "{nav}{search}<main><h1>Search</h1><ul id=hits><li>Searching</li></ul></main><script src=/static/index.js></script><script>setTimeout(()=>{{const q={query:?};hits.innerHTML=INDEX.filter(x=>x.includes(q)).slice(0,20).map((x,i)=>'<li><a href=/guide/'+i+'>'+x+'</a></li>').join('')}},25)</script>"
        ),
        p => {
            let id = p.strip_prefix("/guide/")?;
            format!(
                "{nav}{search}<main><h1>Chapter {id}</h1>{}</main>",
                (0..30)
                    .map(|i| format!(
                        "<h2>Topic {i}</h2><p>{}</p><pre>let x{i} = {i};</pre>",
                        words(i, 50)
                    ))
                    .collect::<String>()
            )
        }
    })
}

fn api(path: &str, query: &str) -> Option<Reply> {
    let list = |n: usize, f: &dyn Fn(usize) -> String| {
        let all: Vec<_> = (0..n).map(f).collect();
        json(serde_json::to_string(&all).unwrap())
    };
    Some(match path {
        "/api/suggest" => list(8, &|i| format!("{query} suggestion {i}")),
        "/api/tree" => json(r#"{"id":"t1"}"#.into()),
        "/api/commits" => list(40, &|i| format!("Commit {}", words(i, 4))),
        "/api/branches" => list(12, &|i| format!("branch-{i}")),
        "/api/stock" => json(r#"{"ok":true}"#.into()),
        "/api/cart" => json(r#"{"count":1}"#.into()),
        "/api/reviews" => list(15, &|i| format!("Review {i}: {}", words(i, 20))),
        "/api/products" => {
            let get = |k: &str| {
                query
                    .split('&')
                    .find_map(|p| p.strip_prefix(k)?.strip_prefix('='))
                    .unwrap_or_default()
            };
            let (page, sort): (usize, _) = (get("page").parse().ok()?, get("sort"));
            let items: Vec<_> = (0..24)
                .map(|i| {
                    let id = page * 24 + i;
                    format!(
                        r#"{{"id":{id},"name":"Item {id} {sort} {}","price":{}}}"#,
                        words(id, 2),
                        10 + id
                    )
                })
                .collect();
            json(format!(
                r#"{{"page":{page},"items":[{}]}}"#,
                items.join(",")
            ))
        }
        _ => return None,
    })
}

fn static_file(path: &str) -> Reply {
    match path.rsplit('.').next() {
        Some("css") => asset("text/css", {
            let rules: String = (0..800)
                .map(|i| format!(".c{i}{{margin:{i}px;color:#333}}\n"))
                .collect();
            format!(
                "body{{font:16px sans-serif}}.dark{{background:#111;color:#eee}}nav ul{{columns:4}}table{{border-spacing:4px}}{rules}"
            )
        }),
        Some("png") => asset("image/png", "not really".into()),
        _ if path.ends_with("index.js") => asset("text/javascript", {
            let all: Vec<_> = (0..4000).map(|i| words(i, 6)).collect();
            format!("const INDEX={}", serde_json::to_string(&all).unwrap())
        }),
        // Real scripts are big and keep the page busy for a while.
        _ => asset("text/javascript", {
            let busy = if path.ends_with("widget.js") { 5 } else { 12 };
            let filler: String = (0..1500)
                .map(|i| format!("function f{i}(a){{return a+{i}}}\n"))
                .collect();
            format!(
                "(()=>{{{filler}const t=performance.now();while(performance.now()-t<{busy});}})()"
            )
        }),
    }
}

fn answer(host: &str, port: u16, target: &str) -> Reply {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path.starts_with("/static/") || host == "cdn.localhost" {
        return static_file(path);
    }
    let q = query.strip_prefix("q=").unwrap_or(query);
    if let Some(r) = api(path, q) {
        return r;
    }
    let q = q.replace('+', " ");
    let (title, body) = match host {
        "wiki.localhost" => ("Wiki", wiki(path, &q)),
        "repo.localhost" => ("Repo", repo(path, &q)),
        "shop.localhost" => ("Shop", shop(path, &q)),
        "blog.localhost" => ("Blog", blog(path, port)),
        "docs.localhost" => ("Docs", docs(path, &q)),
        "talk.localhost" => (
            "Talk",
            Some(
                (0..10)
                    .map(|i| format!("<p>Comment {i}: {}</p>", words(i, 15)))
                    .collect(),
            ),
        ),
        _ => ("", None),
    };
    let css = title.to_lowercase();
    let mut r = document(title, &css, body.as_deref().unwrap_or("not found"), port);
    if body.is_none() {
        r.status = 404;
    }
    r
}

/// Starts the server and returns its port.
pub async fn serve() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let _ = s.set_nodelay(true);
                let mut buf = Vec::new();
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    if s.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                        return;
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let target = head.split(' ').nth(1).unwrap_or("/");
                let host = head
                    .lines()
                    .find_map(|l| l.to_lowercase().strip_prefix("host: ").map(str::to_string))
                    .unwrap_or_default();
                let host = host.split(':').next().unwrap_or_default();
                let r = answer(host, port, target);
                tokio::time::sleep(Duration::from_millis(r.delay)).await;
                let cache = if r.lasting {
                    "max-age=3600"
                } else {
                    "private, max-age=0"
                };
                let head = format!(
                    "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
                    r.status,
                    r.mime,
                    r.body.len()
                );
                let _ = s.write_all((head + &r.body).as_bytes()).await;
            });
        }
    });
    port
}
