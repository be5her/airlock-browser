# Airlock

Let AI act on the web without handing over the keys.

Airlock is a browser built for agents. It drives a real Chromium, but what an agent
sees is compact text with stable element refs, and what it can do is a handful of
typed actions exposed over MCP.

## Status

Built in four phases, each on its own stacked branch.

| Phase | Branch | Contents |
|---|---|---|
| 1 | `feature/phase-1-engine-mcp` | Engine, semantic snapshots and diffs, actions, network capture, egress guard, MCP server |
| 2 | `feature/phase-2-vault` | Encrypted multi-account vault, origin pinning, secret redaction |
| 3 | `feature/phase-3-guard-app` | Sensitive-action gate, write firewall, desktop app with approvals and takeover |
| 4 | `feature/phase-4-power` | Read-only copies of accounts, signing in again by itself, tamper-evident history |

Since then the app has a new design, and can do tasks itself with a model of your choice.

## Install

Download the installer from the [latest release](https://github.com/be5her/airlock-browser/releases/latest).
Airlock also needs Chrome, Chromium or Edge. The installers are not code-signed yet: on Windows, choose
*More info* and *Run anyway*; on macOS, allow it under *System Settings → Privacy & Security*.

On Windows, Airlock updates itself when you tell it to. On macOS and Linux it tells you about new
versions. How releases are made is in [docs/releasing.md](docs/releasing.md).

## Build

Needs stable Rust, Node 22 or newer, and an installed Chrome, Chromium or Edge. The app
uses the system's web view, which on Linux means `libwebkit2gtk-4.1-dev`.

```sh
cd crates/airlock-app/ui && npm ci && npm run build && cd -   # the app's interface
cargo build --release          # target/release/airlock and airlock-app
cargo test --workspace         # end-to-end tests launch a headless browser
npm test --prefix crates/airlock-app/ui
npm run mock --prefix crates/airlock-app/ui    # the interface in a browser, with made-up data
cargo run --example peek -p airlock-core -- https://example.com
cargo run --release --example bench -p airlock-core
```

## The app

`airlock-app` runs the engine, keeps an icon in the tray and opens a window when an agent
is about to do something sensitive: pay, delete, send, change security settings, grant
access, sign out, or upload a file. It shows what the agent wants to do and where, and
waits for *Allow once*, *Allow all of this kind here* (this session, this site) or
*Don't allow*. In a session without an account it asks only about uploads, and about
payments on a page with card fields.

In its main window:

- *Start* takes a task in your own words and does it with an AI model. You choose the model, an
  account or none, and what the agent may do, and can give it a start page and files. Beside the
  live page you see what it writes and does. You can write to it at any time, also instead of
  answering a question, pause it, take over the page, or end it. Later you can go on where it
  stopped, or use the task again.
- *Questions* has everything that waits for you.
- *Accounts* shows which ones are signed in, in use, or need you to sign in again, what
  agents may do in each, and when it was last used. With more than a few you can search
  and filter them. An account leads to its sessions, now and earlier.
- *History* lists what agents did, by day, with what you were asked and answered. Search
  goes through everything: goals, sites, steps and what pages said. Filters narrow it down
  to a day, an account, a site, or what happened, such as "I refused something". A session
  opens as a timeline, where questions, answers, refusals, failures and takeovers stand
  out.
- The sidebar shows what is running, tasks as well as sessions of agents from outside. All
  can be watched live and taken over: the page stays as it is, you use
  mouse and keyboard, and the agent waits until you give it back. An agent can also ask
  for that, for example at a captcha.
- *Settings* has the AI providers, how to connect an agent from outside, the language, the
  passphrase, the browser, how long history is kept, and updates.

The app is in English and Arabic. It follows the system until you choose one under *Settings*,
*Language*. Agents in the app answer in the language you write in. The command line, the installer
and the text file of a session are in English only.

### AI providers

For tasks in the app you need an API key of Anthropic, OpenAI or Google, or a server that is
compatible with one of them, such as one in your own network. Add it under *Settings*, *AI
providers*; Airlock tests it before it is saved. The key is encrypted like your logins and shown to
no model and no website.

Your text and what the pages show go to the provider you choose for a task, which charges you for
it. The app shows an estimate of the cost. Passwords, cookies and tokens do not go there. Agents that
you connect over MCP need none of this and work as before.

`Ctrl+F` or `/` leads to the search, the arrow keys go through lists and steps, with
`Shift` from one important moment to the next, and `Esc` goes back.

## Use from an MCP client

The app's settings show the lines to copy. `airlock mcp` connects to the running app, or
starts it in the background. With `--standalone`, or without the app next to it, it runs
its own engine; sensitive steps are refused then, because there is nobody to ask. Add
`--no-history` to keep no record there.

```json
{ "mcpServers": { "airlock": { "command": "D:/Projects/airlock-browser/target/release/airlock.exe", "args": ["mcp"] } } }
```

## Accounts

In the app, or on the command line:

```sh
airlock account add github-work https://github.com/login   # opens a window to sign in
airlock account add shop https://shop.example --site shop.example --site pay.example
airlock account login github-work                          # again, when it expired
airlock account guard github-work every-change            # or sensitive, read-only
airlock account undo github-work                          # login from before it last changed
airlock account password github-work                      # store it, to renew expired logins
airlock account passphrase                                # protect all accounts
airlock account list
airlock account remove shop
```

An agent can then call `open_session` with `account: "github-work"`. It works signed in,
on that account's sites only, and never sees the password, cookies or tokens. With
`read_only: true` it gets a copy that cannot change anything, as many at once as it likes.

If you store the password (and the key of the authenticator app), Airlock signs the account
in again when the site has signed it out. It opens the address you gave for that and enters
the login there, never on a page an agent chose. The agent is told that it happened, no more.

## History

```sh
airlock history list
airlock history show 3f2a      # step by step; the first letters are enough
airlock history verify         # exit code 2 if anything was changed
airlock history clear
```

It is encrypted, kept for 30 days unless you change that in the settings, and shows if
somebody changed it. It is a record to look at: nothing in it is done again. The app can
save one session as a text file for you. That copy is not encrypted, has no pictures, and
does not show changes.

## Measuring speed

`workflow` browses like an agent, some 60 single steps through the tools over an
encyclopedia, a repository, a shop, a blog and documentation, and checks what each step
brings back.

```sh
cargo run --release --example workflow -p airlock-core -- local --steps   # made-up sites, fixed delays
cargo run --release --example workflow -p airlock-core -- live --steps    # public sites; run it rarely
```

`--steps` shows where the time of each step went: `net` is the time in which a request was
open that the step waited for, `settle.*` what Airlock was waiting for. `--probe` also reads
the page all the time, which slows the run down, and marks requests with a star after which
the text changed. At the end it splits the run into the time for the documents, for requests
that changed the text, for those that did not, and the rest. `--only 0,32,33` runs just
these steps.

To compare two versions, keep a copy of `target/release/examples/workflow` of each. This
runs them by turns, five times each, and also reports lines that only one of them read:

```sh
workflow compare local 5 old.exe new.exe
```

Compare only numbers from one such call: other programs and the network change them.

See [docs/architecture.md](docs/architecture.md) for how it works and what it does
and does not defend against.
