//! What the agent does. Every step is one tool call, and says what has to come back.

pub enum Do {
    Open,
    Go(&'static str),
    GoInTab(&'static str),
    /// The element whose listing contains this, such as `link "Docs"`.
    Click(&'static str),
    /// Element, text, and whether to press Enter.
    Type(&'static str, &'static str, bool),
    Select(&'static str, &'static str),
    Check(&'static str),
    Press(&'static str),
    Hover(&'static str),
    Scroll(&'static str),
    Wait(&'static str),
    Back,
    Forward,
    Reload,
    Switch(&'static str),
    CloseTab,
    Close,
    Read,
    Find(&'static str),
    /// Reads the captured response whose listing contains this, or lists them all.
    Network(&'static str),
}

pub struct Step {
    pub act: Do,
    /// All of it has to be in the answer.
    pub want: &'static [&'static str],
}

impl Step {
    pub fn kind(&self) -> &'static str {
        match self.act {
            Do::Open => "open",
            Do::Go(_) => "navigate",
            Do::GoInTab(_) => "navigate (new tab)",
            Do::Click(_) => "click",
            Do::Type(_, _, false) => "type",
            Do::Type(_, _, true) => "search",
            Do::Select(..) => "select",
            Do::Check(_) => "check",
            Do::Press(_) => "press",
            Do::Hover(_) => "hover",
            Do::Scroll(_) => "scroll",
            Do::Wait(_) => "wait",
            Do::Back | Do::Forward => "back/forward",
            Do::Reload => "reload",
            Do::Switch(_) | Do::CloseTab => "tabs",
            Do::Close => "close",
            Do::Read | Do::Find(_) => "observe",
            Do::Network(_) => "network mode",
        }
    }

    pub fn name(&self) -> String {
        let what = match &self.act {
            Do::Go(s) | Do::GoInTab(s) | Do::Click(s) | Do::Check(s) | Do::Press(s) => s,
            Do::Hover(s) | Do::Scroll(s) | Do::Wait(s) | Do::Switch(s) | Do::Find(s) => s,
            Do::Type(s, _, _) | Do::Select(s, _) | Do::Network(s) => s,
            Do::Forward => "forward",
            _ => "",
        };
        format!("{} {what}", self.kind())
    }
}

const fn s(act: Do, want: &'static [&'static str]) -> Step {
    Step { act, want }
}

use Do::*;

/// Against `site.rs`. PORT stands for its port.
pub const LOCAL: &[Step] = &[
    s(Open, &["session: "]),
    // An encyclopedia.
    s(
        Go("http://wiki.localhost:PORT/"),
        &["# Free encyclopedia", "Footer of Wiki"],
    ),
    s(
        Type("\"Search the site\"", "copper", false),
        &["value=\"copper\""],
    ),
    s(Wait("copper suggestion 7"), &["ok"]),
    s(Find("copper suggestion 7"), &["copper suggestion 7"]),
    s(
        Type("\"Search the site\"", "copper island", true),
        &["# Results for copper island", "Result 29"],
    ),
    s(
        Click("link \"Result 3 about"),
        &["# Found 3", "Section 0 of Found 3"],
    ),
    s(
        Find("Section 39|See also"),
        &["Section 39 of Found 3", "Second article"],
    ),
    s(Scroll("down"), &["scroll: "]),
    s(Scroll("bottom"), &["scroll: "]),
    s(Click("link \"Second article\""), &["# Second article"]),
    s(Back, &["# Found 3"]),
    s(Back, &["# Results for copper island", "Result 29"]),
    s(Forward, &["# Found 3"]),
    s(Read, &["# Found 3"]),
    // A public repository.
    s(
        Go("http://repo.localhost:PORT/tool"),
        &["# acme / tool", "Commit ", "Read me"],
    ),
    s(Click("button \"Switch branches\""), &["branch-11"]),
    s(Click("link \"file7.rs\""), &["# file7.rs", "= 299;"]),
    s(Back, &["# acme / tool", "Commit "]),
    s(Click("link \"Issues\""), &["# Issues", "Issue 49"]),
    s(
        Type("\"Filter issues\"", "crash", true),
        &["Issue 49", "crash"],
    ),
    s(Click("link \"Issue 4:"), &["# Issue 4", "user11 commented"]),
    s(Scroll("bottom"), &["scroll: "]),
    s(Click("link \"Releases\""), &["# Releases", "Version 1.14"]),
    s(Click("\"Assets 0\""), &["tool-0.zip"]),
    s(Back, &["# Issue 4"]),
    s(Reload, &["# Issue 4", "user11 commented"]),
    // A shop whose lists come as JSON.
    s(
        GoInTab("http://shop.localhost:PORT/"),
        &["# Shop", "Item 23 rank"],
    ),
    s(Network("/api/products"), &["items"]),
    s(Click("button \"Load more\""), &["Item 47 rank"]),
    s(Select("select \"Sort\"", "Price"), &["Item 23 price"]),
    s(Scroll("bottom"), &["scroll: "]),
    s(
        Type("\"Search the site\"", "stone", true),
        &["# Results for stone", "Item 23 rank"],
    ),
    s(Click("\"Add Item 2 rank"), &["Cart (1)"]),
    s(Click("/p/5]"), &["# Product 5", "## Reviews", "Review 14"]),
    s(Check("radio \"Large\""), &["checked"]),
    s(Click("button \"Add to cart\""), &["Cart (1)"]),
    s(Back, &["# Results for stone", "Item 23 rank"]),
    s(Hover("/p/9]"), &["Shop"]),
    // A blog, with comments from another site.
    s(
        GoInTab("http://blog.localhost:PORT/"),
        &["# Blog", "Post number 19"],
    ),
    s(
        Click("link \"Post number 3\""),
        &["# Post number 3", "Comment 9"],
    ),
    s(Scroll("down"), &["scroll: "]),
    s(Scroll("down"), &["scroll: "]),
    s(Back, &["# Blog", "Post number 19"]),
    s(
        Click("link \"Older posts\""),
        &["# Older posts", "Post number 39"],
    ),
    s(
        Click("link \"Post number 25\""),
        &["# Post number 25", "Comment 9"],
    ),
    s(Find("Comment"), &["Comment 9"]),
    s(Switch("t2"), &["# Results for stone"]),
    s(Switch("t1"), &["# Issue 4"]),
    s(Switch("t3"), &["# Post number 25"]),
    // Documentation that searches in the page.
    s(Go("http://docs.localhost:PORT/"), &["# Documentation"]),
    s(Click("button \"Dark theme\""), &["Light theme"]),
    s(
        Type("\"Search docs\"", "garden", true),
        &["# Search", "garden"],
    ),
    s(Click("link \""), &["Footer of "]),
    s(
        Go("http://docs.localhost:PORT/guide/12"),
        &["# Chapter 12", "Topic 29"],
    ),
    s(Click("link \"Chapter 13\""), &["# Chapter 13", "Topic 29"]),
    s(Click("link \"Chapter 14\""), &["# Chapter 14", "Topic 29"]),
    s(Press("End"), &["scroll: "]),
    s(Back, &["# Chapter 13"]),
    s(Forward, &["# Chapter 14"]),
    s(Find("Topic 2"), &["Topic 29"]),
    s(CloseTab, &["now on t2"]),
    s(CloseTab, &["now on t1"]),
    s(Click("link \"Code\""), &["# acme / tool", "Commit "]),
    s(Read, &["# acme / tool", "Commit "]),
    s(Close, &["closed"]),
];

/// Public pages that need no account. Reads only, at the pace of one visitor.
pub const LIVE: &[Step] = &[
    s(Open, &["session: "]),
    // An encyclopedia.
    s(
        Go("https://en.wikipedia.org/wiki/Ferris_wheel"),
        &["Terminology and design", "Early history"],
    ),
    s(Find("London Eye"), &["London Eye"]),
    s(Scroll("down"), &["scroll: "]),
    s(
        Type("\"Search Wikipedia\"", "observation wheel history", true),
        &["Search results", "Ferris wheel"],
    ),
    s(Click("link \"Ferris wheel\""), &["Terminology and design"]),
    s(Scroll("bottom"), &["scroll: "]),
    s(Back, &["Search results"]),
    s(
        Go("https://en.wikipedia.org/wiki/Roller_coaster"),
        &["Roller coaster", "Etymology"],
    ),
    s(Find("Etymology|Mechanics"), &["Mechanics"]),
    // A public repository.
    s(
        Go("https://github.com/BurntSushi/ripgrep"),
        &["Cargo.toml", "BurntSushi/ripgrep"],
    ),
    s(Find("README|Installation"), &["Installation"]),
    s(Click("link \"Issues"), &["issues", "opened"]),
    s(Scroll("down"), &["scroll: "]),
    s(
        Go("https://github.com/BurntSushi/ripgrep/tree/master/crates/core"),
        &["main.rs"],
    ),
    s(
        Network("tree-commit-info"),
        &["GET 200", "tree-commit-info"],
    ),
    s(
        Go("https://github.com/BurntSushi/ripgrep/blob/master/CHANGELOG.md"),
        &["CHANGELOG"],
    ),
    s(Back, &["main.rs"]),
    s(
        Go("https://github.com/BurntSushi/ripgrep/releases"),
        &["Releases", "15."],
    ),
    // A shop that fetches its lists, and one that does not.
    s(
        GoInTab("https://webscraper.io/test-sites/e-commerce/ajax"),
        &["E-commerce training site"],
    ),
    s(
        Click("/test-sites/e-commerce/ajax/computers]"),
        &["Computers category"],
    ),
    s(
        Click("/test-sites/e-commerce/ajax/computers/laptops]"),
        &["Laptops", "$"],
    ),
    s(Scroll("bottom"), &["scroll: "]),
    s(Click("/test-sites/e-commerce/ajax/product/"), &["$"]),
    s(Back, &["Laptops"]),
    s(
        Go("https://books.toscrape.com/"),
        &["Books to Scrape", "Travel"],
    ),
    s(
        Click("link \"Travel\""),
        &["11 results", "It's Only the Himalayas"],
    ),
    s(
        Click("link \"It's Only the Himalayas\""),
        &["Product Description", "UPC"],
    ),
    s(Back, &["11 results"]),
    s(Click("link \"Mystery\""), &["32 results"]),
    s(Click("link \"next\""), &["Page 2 of 2"]),
    s(Scroll("down"), &["scroll: "]),
    s(Go("https://www.allbirds.com/"), &["Allbirds", "Shop All"]),
    s(Go("https://www.allbirds.com/collections/mens"), &["Men"]),
    s(Scroll("down"), &["scroll: "]),
    // Blogs.
    s(
        GoInTab("https://blog.rust-lang.org/"),
        &["Posts in 2026", "Announcing Rust 1.100.0"],
    ),
    s(
        Click("link \"Announcing Rust 1.100.0\""),
        &["Announcing Rust 1.100.0", "The Rust Release Team"],
    ),
    s(Scroll("down"), &["scroll: "]),
    s(Scroll("bottom"), &["scroll: "]),
    s(Back, &["Posts in 2026"]),
    s(
        Go("https://simonwillison.net/"),
        &["Simon Willison", "Entries"],
    ),
    s(
        Type("\"Search this site\"", "sqlite", true),
        &["Search", "sqlite"],
    ),
    s(Back, &["Entries"]),
    s(Click("link \"Entries\""), &["Entries"]),
    s(Switch("t1"), &["Releases"]),
    s(Switch("t3"), &["Entries"]),
    // Documentation, with a search that runs in the page.
    s(
        Go("https://docs.python.org/3/"),
        &["Python 3.15", "Tutorial"],
    ),
    s(Select("select \"Theme\"", "Dark"), &["Dark"]),
    s(Click("link \"Tutorial\""), &["Whetting Your Appetite"]),
    s(
        Click("link \"3. An Informal Introduction to Python\""),
        &["Using Python as a Calculator"],
    ),
    s(Press("End"), &["scroll: "]),
    s(Back, &["Whetting Your Appetite"]),
    s(Type("\"Quick search\"", "asyncio", true), &["Search"]),
    s(Wait("Search finished"), &["asyncio"]),
    s(
        Go("https://developer.mozilla.org/en-US/docs/Web/HTTP"),
        &["HTTP: Hypertext Transfer Protocol"],
    ),
    s(Click("button \"CSS\""), &["expanded"]),
    s(Press("Escape"), &["url: "]),
    s(Find("caching|cookies"), &["ookies"]),
    s(
        Go("https://developer.mozilla.org/en-US/docs/Web/HTTP/Guides/Caching"),
        &["Types of caches"],
    ),
    s(Scroll("down"), &["scroll: "]),
    s(CloseTab, &["now on t2"]),
    s(CloseTab, &["now on t1"]),
    s(Close, &["closed"]),
];
