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
| 4 | `feature/phase-4-power` | Session forking, blind re-login, tamper-evident audit log |

## Build

Needs stable Rust and an installed Chrome, Chromium or Edge.

```sh
cargo build --release          # target/release/airlock
cargo test --workspace         # end-to-end tests launch a headless browser
cargo run --example peek -p airlock-core -- https://example.com
cargo run --release --example bench -p airlock-core
```

## Use from an MCP client

```json
{ "mcpServers": { "airlock": { "command": "D:/Projects/airlock-browser/target/release/airlock.exe", "args": ["mcp"] } } }
```

## Accounts

```sh
airlock account add github-work https://github.com/login   # opens a window to sign in
airlock account add shop https://shop.example --site shop.example --site pay.example
airlock account login github-work                          # again, when it expired
airlock account list
airlock account remove shop
```

An agent can then call `open_session` with `account: "github-work"`. It works signed in,
on that account's sites only, and never sees the password, cookies or tokens.

See [docs/architecture.md](docs/architecture.md) for how it works and what it does
and does not defend against.
