//! Finds and launches Chromium with a private debugging pipe.
//!
//! We never use `--remote-debugging-port`: any process on the machine can connect
//! to a TCP debugging port and read every cookie in the browser. Anonymous pipes
//! are only reachable by the two processes holding the handles.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tempfile::TempDir;
use tokio::sync::mpsc;

use crate::client::{Cdp, Event};

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    /// Explicit browser binary; autodetected when `None`.
    pub executable: Option<PathBuf>,
    pub headless: bool,
    pub window_size: Option<(u32, u32)>,
    pub extra_args: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("no Chrome, Chromium or Edge installation found; set AIRLOCK_CHROME to its path")]
    NotFound,
    #[error("could not start the browser: {0}")]
    Io(#[from] io::Error),
}

/// A running browser. Dropping it kills the whole process tree and deletes the
/// scratch profile.
pub struct BrowserProcess {
    child: Mutex<Child>,
    #[cfg(windows)]
    _job: win::Job,
    // Declared last: removed after the process is dead.
    profile: Option<TempDir>,
}

impl BrowserProcess {
    pub fn pid(&self) -> u32 {
        self.child.lock().id()
    }

    pub fn profile(&self) -> Option<&Path> {
        self.profile.as_ref().map(TempDir::path)
    }

    pub fn kill(&self) {
        let mut child = self.child.lock();
        // SAFETY: the child leads its own process group and has not been reaped,
        // so the id cannot have been recycled.
        #[cfg(unix)]
        if let Ok(None) = child.try_wait() {
            unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
        }
        let _ = child.kill();
        // Windows can take many seconds to finish tearing down a killed browser,
        // and nothing depends on it.
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        // The job first: it takes the renderers and GPU process down together with
        // the browser, so none of them is left holding files.
        #[cfg(windows)]
        self._job.terminate();
        self.kill();
        if let Some(dir) = self.profile.take() {
            let path = dir.keep();
            let start = Instant::now();
            // Windows releases file locks a moment after a process dies. Whatever
            // is left after that is swept by the next launch.
            while start.elapsed() < Duration::from_secs(2) {
                if std::fs::remove_dir_all(&path).is_ok() || !path.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            tracing::warn!("could not remove scratch profile {}", path.display());
        }
    }
}

pub fn find_browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AIRLOCK_CHROME") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    candidates().into_iter().find(|p| p.is_file())
}

#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for rel in [
        r"Google\Chrome\Application\chrome.exe",
        r"Chromium\Application\chrome.exe",
        r"Microsoft\Edge\Application\msedge.exe",
    ] {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var) {
                out.push(Path::new(&base).join(rel));
            }
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn candidates() -> Vec<PathBuf> {
    [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn candidates() -> Vec<PathBuf> {
    let names = [
        "google-chrome-stable",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
    ];
    std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .flat_map(|d| names.iter().map(move |n| d.join(n)))
                .collect()
        })
        .unwrap_or_default()
}

fn base_args(profile: &Path, headless: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--no-startup-window",
        "--no-service-autorun",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-default-apps",
        "--disable-extensions",
        "--disable-sync",
        "--disable-domain-reliability",
        "--disable-client-side-phishing-detection",
        "--disable-breakpad",
        "--disable-crash-reporter",
        "--disable-prompt-on-repost",
        "--disable-hang-monitor",
        "--metrics-recording-only",
        "--password-store=basic",
        "--use-mock-keychain",
        "--mute-audio",
        // Agents drive many tabs at once; none of them may be throttled for
        // being in the background.
        "--disable-background-timer-throttling",
        "--disable-backgrounding-occluded-windows",
        "--disable-renderer-backgrounding",
        // WebRTC would otherwise open UDP sockets that skip the egress proxy.
        "--webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        // The default context is never used. Point it at a dead proxy so nothing
        // can leave through it by accident.
        "--proxy-server=http://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>",
        // Back/forward cache and prerendering create documents outside the
        // lifecycle we track, and prerendering issues unrequested traffic.
        "--disable-features=BackForwardCache,Prerender2,SpeculationRulesPrefetchFuture,Translate,OptimizationHints,MediaRouter,DialMediaRouteProvider,AutofillServerCommunication,InterestFeedContentSuggestions",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(format!("--user-data-dir={}", profile.display()));
    if headless {
        args.push("--headless=new".into());
        args.push("--hide-scrollbars".into());
    }
    args
}

fn user_agent(major: u32, edge: bool) -> String {
    let os = if cfg!(windows) {
        "Windows NT 10.0; Win64; x64"
    } else if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else {
        "X11; Linux x86_64"
    };
    let suffix = if edge {
        format!(" Edg/{major}.0.0.0")
    } else {
        String::new()
    };
    format!(
        "Mozilla/5.0 ({os}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36{suffix}"
    )
}

#[cfg(windows)]
fn browser_major(exe: &Path) -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the buffer outlives every pointer into it, and the root block of a
    // version resource is a VS_FIXEDFILEINFO.
    unsafe {
        let len = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, len, buf.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info: *mut VS_FIXEDFILEINFO = std::ptr::null_mut();
        let mut size = 0;
        let root = [u16::from(b'\\'), 0];
        let ok = VerQueryValueW(
            buf.as_ptr().cast(),
            root.as_ptr(),
            (&raw mut info).cast(),
            &mut size,
        );
        if ok == 0 || info.is_null() || (size as usize) < size_of::<VS_FIXEDFILEINFO>() {
            return None;
        }
        Some(info.read_unaligned().dwFileVersionMS >> 16)
    }
}

#[cfg(unix)]
fn browser_major(exe: &Path) -> Option<u32> {
    let out = Command::new(exe).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.split_whitespace()
        .find_map(|w| w.split_once('.')?.0.parse().ok())
}

const PROFILE_PREFIX: &str = "airlock-profile-";

/// Removes scratch profiles whose owner died without cleaning up. The owner's pid
/// is part of the directory name.
fn sweep_stale_profiles() {
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for e in dir.flatten() {
        let name = e.file_name();
        let owner = name
            .to_str()
            .and_then(|n| n.strip_prefix(PROFILE_PREFIX))
            .and_then(|n| n.split_once('-'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok());
        if owner.is_some_and(|pid| pid != std::process::id() && !process_exists(pid)) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(windows)]
fn process_exists(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: the handle is closed before returning.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            // Anything but "no such pid" (say, access denied) means it is alive.
            return GetLastError() != ERROR_INVALID_PARAMETER;
        }
        CloseHandle(h);
        true
    }
}

#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    let found = unsafe { libc::kill(pid as i32, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

pub fn launch(
    opts: &LaunchOptions,
) -> Result<(BrowserProcess, Cdp, mpsc::UnboundedReceiver<Event>), LaunchError> {
    let exe = match &opts.executable {
        Some(p) => p.clone(),
        None => find_browser().ok_or(LaunchError::NotFound)?,
    };
    sweep_stale_profiles();
    let profile = tempfile::Builder::new()
        .prefix(&format!("{PROFILE_PREFIX}{}-", std::process::id()))
        .tempdir()?;
    let mut args = base_args(profile.path(), opts.headless);
    if let Some((w, h)) = opts.window_size {
        args.push(format!("--window-size={w},{h}"));
    }
    // Headless Chrome names itself differently. A session that moves between a
    // headless and a visible browser must keep one identity, or sites log it out.
    if opts.headless
        && let Some(major) = browser_major(&exe)
    {
        let edge = exe
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().contains("edge"));
        args.push(format!("--user-agent={}", user_agent(major, edge)));
    }
    args.extend(opts.extra_args.iter().cloned());

    let mut cmd = Command::new(exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg_attr(unix, expect(unused_mut))]
    let (mut child, reader, writer) = spawn_with_pipes(cmd)?;
    #[cfg(windows)]
    let job = win::Job::assign(&child).inspect_err(|_| {
        let _ = child.kill();
    })?;

    let (cdp, events) = Cdp::new(reader, writer);
    Ok((
        BrowserProcess {
            child: Mutex::new(child),
            #[cfg(windows)]
            _job: job,
            profile: Some(profile),
        },
        cdp,
        events,
    ))
}

#[cfg(windows)]
fn spawn_with_pipes(mut cmd: Command) -> io::Result<(Child, File, File)> {
    use std::os::windows::io::{AsRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    // Handles are briefly inheritable, so two concurrent launches could leak pipe
    // ends into each other's child. Serialise them.
    static SPAWN: Mutex<()> = Mutex::new(());
    let _guard = SPAWN.lock();

    let (child_in, our_out) = io::pipe()?;
    let (our_in, child_out) = io::pipe()?;
    let h_in = child_in.as_raw_handle();
    let h_out = child_out.as_raw_handle();
    for h in [h_in, h_out] {
        // SAFETY: both handles are live for the duration of this function.
        if unsafe { SetHandleInformation(h as _, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    cmd.arg(format!(
        "--remote-debugging-io-pipes={},{}",
        h_in as usize, h_out as usize
    ));
    let child = cmd.spawn()?;
    // Our copies of the child's ends must close, or we would never see EOF.
    drop(child_in);
    drop(child_out);
    Ok((
        child,
        File::from(OwnedHandle::from(our_in)),
        File::from(OwnedHandle::from(our_out)),
    ))
}

#[cfg(unix)]
fn spawn_with_pipes(mut cmd: Command) -> io::Result<(Child, File, File)> {
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;

    let (child_in, our_out) = io::pipe()?;
    let (our_in, child_out) = io::pipe()?;
    let (r, w) = (child_in.as_raw_fd(), child_out.as_raw_fd());
    cmd.process_group(0);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            // Move both clear of 3 and 4 first, so neither dup2 clobbers the other.
            let r2 = libc::fcntl(r, libc::F_DUPFD_CLOEXEC, 10);
            let w2 = libc::fcntl(w, libc::F_DUPFD_CLOEXEC, 10);
            if r2 < 0 || w2 < 0 || libc::dup2(r2, 3) < 0 || libc::dup2(w2, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    drop(child_in);
    drop(child_out);
    Ok((
        child,
        File::from(OwnedFd::from(our_in)),
        File::from(OwnedFd::from(our_out)),
    ))
}

#[cfg(windows)]
mod win {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;
    use windows_sys::Win32::System::JobObjects::*;

    /// Kill-on-close job: the browser cannot outlive us even if we crash.
    pub struct Job(OwnedHandle);

    impl Job {
        pub fn assign(child: &Child) -> io::Result<Self> {
            // SAFETY: plain Win32 calls with valid pointers; the handle is owned
            // immediately after the null check.
            unsafe {
                let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if raw.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = OwnedHandle::from_raw_handle(raw as _);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as _,
                    size_of_val(&info) as u32,
                ) == 0
                    || AssignProcessToJobObject(raw, child.as_raw_handle() as _) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self(job))
            }
        }

        pub fn terminate(&self) {
            // SAFETY: the job handle is valid while `self` lives.
            unsafe { TerminateJobObject(self.0.as_raw_handle() as _, 1) };
        }
    }
}
