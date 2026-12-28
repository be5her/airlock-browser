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
lines of text with interactive elements inline: `[3e12 button "Save"]`. The number
before `e` identifies the document and the one after it the element, so a ref can never
be applied to a different page than the one it came from. Hidden, off-screen and
visually-hidden content is left out. Password and card values never leave the browser.

After each action the core waits for the page to settle (navigation, requests, DOM
mutations) and returns a line diff against what the agent last saw.

JSON fetched by the page is captured and can be read directly with `mode=network`.

## Egress guard

Every context is forced through its own loopback proxy, including loopback traffic,
workers, WebSockets and beacons. The proxy tunnels TLS untouched. It refuses private
and loopback addresses, resolves names itself and connects to the address it checked,
which rules out DNS rebinding. Trackers are dropped there too.

## Threat model

Trusted: the Airlock process, the browser binary, the user's OS account.
Untrusted: every web page, and the agent, which may be acting on injected instructions.

Not defended against: malware already running as the same user, browser zero-days, and
a site attacking its own users.

Known limits in phase 1, addressed later: no accounts, no gate on sensitive actions.
A system-wide HTTP proxy setting is not honoured; traffic goes out directly.
