use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use airlock_vault::{KeyStore, OsKeyStore};

use crate::approvals::Approvals;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Browser binary; autodetected when `None`.
    pub executable: Option<PathBuf>,
    pub headless: bool,
    /// Ready-to-use contexts kept waiting so that opening a session is instant.
    pub warm_sessions: usize,
    pub max_sessions: usize,
    pub max_tabs: usize,
    pub idle_timeout: Duration,
    pub block_trackers: bool,
    /// Hosts that may resolve to loopback or private addresses.
    pub private_hosts: Vec<String>,
    pub downloads_dir: PathBuf,
    pub viewport: (u32, u32),
    pub vault: VaultConfig,
    /// Where the user is asked about sensitive steps.
    pub approvals: Arc<Approvals>,
    /// For how many days it is kept what agents did. 0 keeps nothing.
    pub history_days: u32,
    /// How long a tool call waits for an answer. MCP clients give up on calls after a
    /// minute by default.
    pub patience: Duration,
    /// A person is at the keyboard: leave dialogs, files and navigation to them.
    pub interactive: bool,
}

/// Where accounts are kept. Opened on first use.
#[derive(Clone)]
pub struct VaultConfig {
    pub dir: PathBuf,
    pub keys: Arc<dyn KeyStore>,
}

impl std::fmt::Debug for VaultConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("VaultConfig").field(&self.dir).finish()
    }
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            dir: data_dir().join("vault"),
            keys: Arc::new(OsKeyStore),
        }
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            executable: None,
            headless: true,
            warm_sessions: 1,
            max_sessions: 32,
            max_tabs: 12,
            idle_timeout: Duration::from_secs(30 * 60),
            block_trackers: true,
            private_hosts: Vec::new(),
            downloads_dir: data_dir().join("downloads"),
            viewport: (1280, 900),
            vault: VaultConfig::default(),
            approvals: Approvals::new(),
            history_days: 30,
            patience: Duration::from_secs(45),
            interactive: false,
        }
    }
}

/// Per-user directory for everything Airlock stores.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("AIRLOCK_HOME") {
        return d.into();
    }
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base =
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.unwrap_or_else(std::env::temp_dir).join("Airlock")
}
