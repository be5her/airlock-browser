# Releasing

Nothing is released by hand: two workflows build and publish GitHub Releases. The version in `Cargo.toml` is stamped during those builds and never committed. The `vX.Y.Z` tags are the record, and the committed value is only what local builds report.

**Beta, when you run it** ([beta.yml](../.github/workflows/beta.yml)). When `main` has what testers should get, open Actions → Beta → **Run workflow** on `main`, or `gh workflow run beta.yml --ref main`. It builds the Windows installer as `X.Y.(Z+1)-beta.N`, where `X.Y.Z` is the last stable release and `N` counts the commits since it, and publishes it as a prerelease. Running it again with nothing new does nothing. Only the ten newest betas are kept. A beta that fails to build leaves only a draft; fix it on `main` and run it again. The workflow does not run the workspace's tests, so look at CI on `main` first.

**Stable, on every merge into `stable`** ([stable.yml](../.github/workflows/stable.yml)).

1. Open a pull request from `main` into `stable`. The workflow comments the version and the notes: the last stable version bumped by the largest pull request merged since. `breaking` bumps major (minor while the version is 0.x), `enhancement`, `design`, a `feat/…` branch or a `feat:` title bumps minor, anything else patch. A label `release:major`, `release:minor` or `release:patch` on this pull request decides instead.
2. Merge it with **Create a merge commit**, never squash or rebase, or the next plan would count everything again. The workflow refuses to release a squashed merge.
3. It builds Windows, macOS (Apple silicon and Intel) and Linux into a draft and publishes that as the latest release.

If a stable build fails, fix it on `main` and open the next pull request into `stable`. Delete the leftover draft if the version changed. Hotfixes go through `main` too.

Label pull requests before merging: `breaking`, `enhancement` (New), `design` (Look and feel), `bug` (Fixes) or `documentation`. `skip-changelog` leaves one out of the notes.

## The signing key

Installed copies accept only updates signed with the key whose public half is in `tauri.conf.json`. The private half is the repository secret `TAURI_SIGNING_PRIVATE_KEY`. Keep a copy somewhere safe: GitHub does not show it again, and without it every user has to install the next version by hand. Whoever has it can make updates that Airlock installs.

This is not code signing. The installers carry no Windows certificate or Apple signature, so both systems warn before the first start.

## Updates in the app

Airlock looks for a newer release shortly after its start and every six hours, or every hour with **Beta builds** on (Settings, Windows only). It asks GitHub's API, without signing in. Nothing is downloaded until the user clicks. On Windows the update is installed when they restart from the app or quit it: sessions are closed and accounts saved first, then the installer runs and starts the app again. Copies on macOS and from the `.deb` only say that there is a new version and link to it. Turning beta builds off never goes back to an older version.

Agents stay connected. Their `airlock mcp` keeps running from a renamed file, since Windows does not let a running program be overwritten, and finds the new app at its next call. So a new version of the app has to understand the `airlock mcp` of the one before it.

`scripts/release/package.mjs` builds the installer for this platform into `release/`. CI runs `scripts/release/update-test.mjs`, which installs a version on Windows and updates it to the next through the app's window.
