//! Finds newer releases on GitHub, and on Windows installs them.
//!
//! Nothing is downloaded until the user asks for it. What is downloaded has to carry the
//! signature of the key in `tauri.conf.json`, made for exactly that version. Agents have
//! no part in this.

use std::time::Duration;

use parking_lot::Mutex;
use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::utils::config::BundleType;
use tauri::utils::platform::bundle_type;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::App;

const REPO: &str = "be5her/airlock-browser";
/// Tells the app that the installer has just started it again.
pub const UPDATED: &str = "--updated";

const HOUR: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    Idle,
    Checking,
    Latest,
    Available,
    Downloading,
    Ready,
    Installing,
}

/// What the user sees of it.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    current: Version,
    supported: bool,
    installable: bool,
    /// Why it cannot look for updates or install them.
    note: Option<&'static str>,
    /// Beta builds are made for Windows only.
    beta_supported: bool,
    beta: bool,
    status: Status,
    /// The newer version there is.
    version: Option<Version>,
    percent: Option<u8>,
    error: Option<String>,
    checked: Option<u64>,
}

pub struct Updates {
    shown: Mutex<Shown>,
    /// Downloaded and verified.
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    /// One thing at a time.
    busy: tokio::sync::Mutex<()>,
}

/// Whether this copy can look for updates and install them, or why not.
fn support() -> (bool, bool, Option<&'static str>) {
    let in_bundle = std::env::current_exe()
        .is_ok_and(|p| p.parent().is_some_and(|d| d.ends_with("Contents/MacOS")));
    match bundle_type() {
        Some(BundleType::Nsis) => (true, true, None),
        // It is not signed, so the system would treat the new one as a stranger.
        Some(BundleType::App) if in_bundle => (
            true,
            false,
            Some("On macOS, Airlock tells you about new versions and you install them yourself."),
        ),
        Some(BundleType::Deb) => (
            true,
            false,
            Some(
                "Installed from a package. Airlock tells you about new versions and you install them yourself.",
            ),
        ),
        _ => (
            false,
            false,
            Some("Only installed copies look for updates."),
        ),
    }
}

impl Updates {
    pub fn new(app: &AppHandle) -> Self {
        let (supported, installable, note) = support();
        Self {
            shown: Mutex::new(Shown {
                current: app.package_info().version.clone(),
                supported,
                installable,
                note,
                beta_supported: installable,
                beta: false,
                status: Status::Idle,
                version: None,
                percent: None,
                error: None,
                checked: None,
            }),
            ready: Mutex::default(),
            busy: Default::default(),
        }
    }

    pub fn shown(&self, beta: bool) -> Shown {
        Shown {
            beta,
            ..self.shown.lock().clone()
        }
    }

    /// Where the user can read about the offered version.
    pub fn page(&self) -> String {
        let all = format!("https://github.com/{REPO}/releases");
        match &self.shown.lock().version {
            Some(v) => format!("{all}/tag/v{v}"),
            None => all,
        }
    }

    /// Forgets a downloaded beta, for a user who does not want betas any more.
    pub fn drop_beta(&self) {
        let mut shown = self.shown.lock();
        let beta = shown.version.as_ref().is_some_and(|v| !v.pre.is_empty());
        if beta && shown.status == Status::Ready {
            *self.ready.lock() = None;
            shown.status = Status::Idle;
            shown.version = None;
        }
    }
}

fn set(app: &AppHandle, change: impl FnOnce(&mut Shown)) {
    change(&mut app.state::<App>().updates.shown.lock());
    let _ = app.emit("changed", ());
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// The newest version above `current` that may be offered.
fn newest(releases: &[Release], current: &Version, beta: bool) -> Option<Version> {
    releases
        .iter()
        .filter(|r| !r.draft && (beta || !r.prerelease))
        .filter_map(|r| Version::parse(r.tag_name.strip_prefix('v')?).ok())
        .filter(|v| v > current && (beta || v.pre.is_empty()))
        .max()
}

/// Where releases are listed and downloaded. The variable is for testing the updater; what
/// comes from there has to be signed all the same.
fn places() -> (String, String) {
    match std::env::var("AIRLOCK_UPDATE_FEED") {
        Ok(f) => (format!("{f}/api"), format!("{f}/download")),
        Err(_) => (
            format!("https://api.github.com/repos/{REPO}/releases"),
            format!("https://github.com/{REPO}/releases/download"),
        ),
    }
}

fn explain(e: reqwest::Error) -> String {
    match e.status().map(|s| s.as_u16()) {
        Some(403 | 429) => "GitHub takes no more questions for now. Try again in an hour.".into(),
        Some(s) => format!("GitHub answered with an error ({s})."),
        None if e.is_decode() => "GitHub's answer was not understood.".into(),
        None => "GitHub could not be reached.".into(),
    }
}

async fn releases(beta: bool) -> Result<Vec<Release>, reqwest::Error> {
    // The one the updater uses. Does nothing if there is one already.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .user_agent("airlock")
        .timeout(Duration::from_secs(30))
        .build()?;
    let (list, _) = places();
    let url = if beta {
        format!("{list}?per_page=50")
    } else {
        // Never a prerelease.
        format!("{list}/latest")
    };
    let answer = client.get(url).send().await?;
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    let answer = answer.error_for_status()?;
    if beta {
        answer.json().await
    } else {
        Ok(vec![answer.json().await?])
    }
}

pub async fn check(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<App>();
    let updates = &state.updates;
    let Ok(_one) = updates.busy.try_lock() else {
        return Ok(());
    };
    let before = updates.shown.lock().clone();
    if !before.supported || before.status == Status::Ready {
        return Ok(());
    }
    set(app, |s| {
        s.status = Status::Checking;
        s.error = None;
    });
    let beta = before.beta_supported && state.settings.lock().beta_builds;
    let found = releases(beta).await;
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    set(app, |s| match found {
        Ok(all) => {
            s.version = newest(&all, &s.current, beta);
            s.status = if s.version.is_some() {
                Status::Available
            } else {
                Status::Latest
            };
            s.checked = Some(now);
        }
        Err(e) => {
            s.status = before.status;
            s.error = Some(explain(e));
        }
    });
    Ok(())
}

async fn fetch(app: &AppHandle, version: &Version) -> Result<(Update, Vec<u8>), String> {
    let say = |e: tauri_plugin_updater::Error| format!("The update could not be downloaded: {e}");
    let (_, files) = places();
    let manifest = format!("{files}/v{version}/latest.json");
    let manifest = manifest.parse().map_err(|_| "Bad address".to_string())?;
    let update = app
        .updater_builder()
        .endpoints(vec![manifest])
        .map_err(say)?
        .installer_arg(UPDATED)
        // No limit on the whole, which takes long on a slow line.
        .configure_client(|c| {
            c.connect_timeout(Duration::from_secs(30))
                .read_timeout(Duration::from_secs(60))
        })
        .build()
        .map_err(say)?
        .check()
        .await
        .map_err(say)?
        .filter(|u| u.version == version.to_string())
        .ok_or("The update could not be downloaded: it is not the version that was announced")?;
    let mut got = 0;
    let progress = |chunk: usize, total: Option<u64>| {
        got += chunk as u64;
        let percent = total.filter(|t| *t > 0).map(|t| (got * 100 / t).min(100));
        app.state::<App>().updates.shown.lock().percent = percent.map(|p| p as u8);
    };
    let bytes = update.download(progress, || {}).await.map_err(say)?;
    Ok((update, bytes))
}

pub async fn download(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<App>();
    let updates = &state.updates;
    let Ok(_one) = updates.busy.try_lock() else {
        return Ok(());
    };
    let shown = updates.shown.lock().clone();
    let version = match shown.version {
        Some(v) if shown.installable && shown.status == Status::Available => v,
        _ => return Err("There is nothing to download".into()),
    };
    set(app, |s| {
        s.status = Status::Downloading;
        s.percent = None;
        s.error = None;
    });
    let done = fetch(app, &version).await;
    let (status, result) = match done {
        Ok(r) => {
            *updates.ready.lock() = Some(r);
            (Status::Ready, Ok(()))
        }
        Err(e) => (Status::Available, Err(e)),
    };
    set(app, |s| {
        s.status = status;
        s.percent = None;
    });
    result
}

/// Starts the installer, which ends this process. Returns only if that failed.
async fn run_installer(update: Update, bytes: Vec<u8>) -> String {
    let done = tokio::task::spawn_blocking(move || update.install(bytes)).await;
    match done {
        Ok(Ok(())) => "The installer did not start".into(),
        Ok(Err(e)) => format!("The update could not be installed: {e}"),
        Err(e) => format!("The update could not be installed: {e}"),
    }
}

pub async fn install(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<App>();
    let updates = &state.updates;
    let Ok(_one) = updates.busy.try_lock() else {
        return Ok(());
    };
    if let Some(s) = &*state.signing_in.lock() {
        return Err(format!("Finish signing in to {:?} first", s.name));
    }
    let Some((update, bytes)) = updates.ready.lock().clone() else {
        return Err("Download the update first".into());
    };
    set(app, |s| s.status = Status::Installing);
    let failed = {
        let _last = state.replacing.lock().await;
        let old = {
            let mut r = state.running.lock();
            // Agents wait for the new version from here on.
            r.host = None;
            r.engine.clone()
        };
        // Saves the conversations and the open accounts.
        state.tasks.end_all("Airlock was updated").await;
        old.shutdown().await;
        run_installer(update, bytes).await
    };
    crate::replace_engine(app).await;
    set(app, |s| s.status = Status::Ready);
    Err(failed)
}

/// Installs what was downloaded, if anything. The app stays closed.
pub async fn install_on_quit(app: &AppHandle) {
    let ready = app.state::<App>().updates.ready.lock().take();
    if let Some((update, bytes)) = ready {
        let failed = run_installer(update.restart_after_install(false), bytes).await;
        eprintln!("airlock: {failed}");
    }
}

/// Looks for updates soon after the start and then every six hours, or every hour for
/// users of beta builds.
pub async fn watch(app: AppHandle) {
    let state = app.state::<App>();
    if !state.updates.shown.lock().supported {
        return;
    }
    tokio::time::sleep(Duration::from_secs(20)).await;
    let mut hours = 0;
    loop {
        if hours == 0 || state.settings.lock().beta_builds {
            let _ = check(&app).await;
        }
        tokio::time::sleep(HOUR).await;
        hours = (hours + 1) % 6;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_the_newest_version_of_the_channel() {
        let r = |tag: &str, draft, prerelease| Release {
            tag_name: tag.into(),
            draft,
            prerelease,
        };
        let all = [
            r("v0.2.1-beta.9", false, true),
            r("v0.2.1-beta.10", false, true),
            r("v0.2.0", false, false),
            r("v0.9.0", true, false),
            r("nightly", false, false),
        ];
        let offered = |current: &str, beta| {
            newest(&all, &current.parse().unwrap(), beta).map(|v| v.to_string())
        };
        assert_eq!(offered("0.1.0", false).as_deref(), Some("0.2.0"));
        assert_eq!(offered("0.1.0", true).as_deref(), Some("0.2.1-beta.10"));
        // Leaving the beta channel never goes back.
        assert_eq!(offered("0.2.1-beta.9", false), None);
        assert_eq!(offered("0.2.1-beta.10", true), None);
        assert_eq!(
            offered("0.2.0-beta.3", true).as_deref(),
            Some("0.2.1-beta.10")
        );
        assert_eq!(offered("0.2.0-beta.3", false).as_deref(), Some("0.2.0"));
    }
}
