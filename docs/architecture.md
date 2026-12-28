# Architecture

## Crates

- `airlock-cdp`: launches Chromium and speaks the DevTools protocol over inherited
  anonymous pipes. There is no debugging TCP port, because any local process could
  use one to read every session.
- `airlock-core`: sessions, snapshots, actions, egress guard, tools, MCP server.
- `airlock-cli`: the `airlock` binary.

## A session

Each session is an in-memory browser context with its own cookie jar, storage and
egress proxy. Nothing it stores is written to disk except downloads. A small pool of
contexts is prepared ahead of time, so opening one is instant.

## Reading a page

`inject.js` runs in an isolated world of every frame. It walks the DOM once and emits
lines of text with interactive elements inline: `[kqx12 button "Save"]`. The letters
are random and identify the document, the number identifies the element. A ref can
therefore never be applied to a different page than the one it came from, and a page
cannot guess one to forge an element in its text. Hidden, off-screen and
visually-hidden content is left out. Password and card values never leave the browser;
they are masked in screenshots too.

Everything a page controls is returned inside a `<page untrusted="true" id="…">` block
whose id is random per reply. Text outside the block is Airlock's own.

After each action the core waits for the page to settle (navigation, requests, DOM
mutations) and returns a line diff against what the agent last saw. Only requests that
the action started, directly or as a short chain, are waited for: pages poll and stream
all the time. A click is checked at every frame level, so an overlay in a parent page
cannot swallow or redirect it. A page that stops answering is reported within seconds,
and the next `navigate` replaces its tab.

JSON fetched by the page is captured and can be read directly with `mode=network`.

## Egress guard

Every context is forced through its own loopback proxy, including loopback traffic,
workers, WebSockets and beacons. The proxy tunnels TLS untouched. It refuses private
and loopback addresses, resolves names itself and connects to the address it checked,
which rules out DNS rebinding. Trackers are dropped there too, unless the agent goes to
that site itself.

## Account state (phase 2)

An account never gets a Chrome profile directory. Its state (cookies, localStorage,
sessionStorage, IndexedDB) is exported from the in-memory context, sealed into the
vault, and imported into a fresh in-memory context the next time. Chrome therefore never
writes a login to disk, sessions stay cheap, and the same export/import serves handing a
session to the user in a visible window (phase 3) and forking one (phase 4).

## Threat model

Trusted: the Airlock process, the browser binary, the user's OS account.
Untrusted: every web page, and the agent, which may be acting on injected instructions.

Not defended against: malware already running as the same user, browser zero-days, and
a site attacking its own users.

Known limits in phase 1, addressed later: no accounts, no gate on sensitive actions.
A system-wide HTTP proxy setting is not honoured; traffic goes out directly.
