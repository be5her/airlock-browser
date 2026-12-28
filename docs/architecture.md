# Architecture

## Crates

- `airlock-cdp`: launches Chromium and speaks the DevTools protocol over inherited
  anonymous pipes. There is no debugging TCP port, because any local process could
  use one to read every session.
- `airlock-core`: sessions, snapshots, actions, egress guard, tools, MCP server.
- `airlock-vault`: encrypted account store.
- `airlock-cli`: the `airlock` binary.

## A session

Each session is an in-memory browser context with its own cookie jar, storage and
egress proxy. Nothing it stores is written to disk except downloads. A small pool of
contexts is prepared ahead of time, so opening one is instant.

## Reading a page

`inject.js` runs in an isolated world of every frame. It walks the DOM once and emits
lines of text with interactive elements inline: `[kqx12 button "Save"]`. The letters
identify the document and are never reused within a session, the number identifies the
element. A ref can therefore never be applied to a different page than the one it came
from. The letters come in random order, so a page cannot guess one to forge an element
in its text. Hidden, off-screen and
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

## Accounts

`airlock-vault` stores each account as one sealed file (XChaCha20-Poly1305, fresh nonce
per write, vault id and file name authenticated). The key is random and kept in the vault
itself, sealed with a second key that lives in the operating system's credential store, so
that the outer protection can change without rewriting every account. Account names and
sites are sealed too. The state from before the last session that changed an account is
kept as well; `airlock account undo` goes back to it.

The user signs in through `airlock account add`, in a visible browser window no agent is
connected to. An agent then opens a session by account name. It never handles a password,
cookie or token.

An account never gets a Chrome profile directory. Its state (cookies, localStorage,
sessionStorage, IndexedDB) is imported into a fresh in-memory context and exported again
while in use and on close, so Chrome never writes a login to disk. Storage is moved
through an empty document that Airlock serves for the origin: no request is made and none
of the site's code runs. The same mechanism will serve handing a session to the user in a
visible window (phase 3) and forking one (phase 4).

- **One user at a time.** A lock file held by the process prevents two sessions from
  rotating the same tokens.
- **Pinned to its sites.** Every top-level document request, redirects and popups
  included, must go to one of the account's sites. Embedded frames and subresources are
  the site's own business, wherever they lead: payment and bank checks depend on that.
  Only state belonging to those sites is stored: signing in through another provider does
  not store that provider's login, unless it is added with `--site`.
- **Signing in is the user's part.** An agent cannot type into password fields of a
  signed-in session. It could otherwise replace the stored login with somebody else's and
  have the user's data saved there.
- **Scrubbed output.** The account's credentials, including ones the site issued a moment
  ago, are matched against everything returned to the agent and masked in screenshots, so
  a page that prints its own session token does not leak it. This happens before a page is
  searched or cut to size, so an agent cannot find a token out piece by piece. A page that deliberately
  re-encodes a token gets past this, but it could as well send it to its own server.
- **A lost cookie jar is not saved.** When Chrome's network process dies, a new one starts
  empty. A marker cookie tells that apart from a sign-out, and the stored login is put
  back.

Not carried over: non-extractable WebCrypto keys (WhatsApp Web, device-bound sessions),
service workers, caches, and storage partitioned under another site. Object stores that
do not fit into 8 MB per origin, or hold more than 5000 records, keep the last copy that
did. Someone who can write the vault's files can put an older copy of an account back.

## Threat model

Trusted: the Airlock process, the browser binary, the user's OS account.
Untrusted: every web page, and the agent, which may be acting on injected instructions.

Not defended against: anything already running as the same user, which can ask the
credential store for the key just as Airlock does (this includes an agent that has a
shell), browser zero-days, and a site attacking its own users.

Airlock keeps credentials from the agent, not content. What an agent reads in one session
it can repeat in another; only the credentials themselves are out of its reach.

Known limits, addressed later: no gate on sensitive actions (phase 3), and an expired login
needs the user to sign in again (phase 4).
A system-wide HTTP proxy setting is not honoured; traffic goes out directly.
