//! What the user can configure. The browser and its proxies are built from it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use airlock_core::EngineConfig;
use serde::{Deserialize, Serialize};

use crate::lang::Lang;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Browser binary; found automatically when `None`.
    pub chrome: Option<PathBuf>,
    /// Hosts that may resolve to private addresses.
    pub private_hosts: Vec<String>,
    pub block_trackers: bool,
    /// For how many days it is kept what agents did. 0 keeps nothing.
    pub history_days: u32,
    /// Offer beta builds as updates too.
    pub beta_builds: bool,
    /// Of the app. That of the system when `None`.
    #[serde(deserialize_with = "known")]
    pub language: Option<Lang>,
}

/// A language that only a later version has must not cost the other settings.
fn known<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Lang>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            chrome: None,
            private_hosts: Vec::new(),
            block_trackers: true,
            history_days: EngineConfig::default().history_days,
            beta_builds: false,
            language: None,
        }
    }
}

impl Settings {
    fn file(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    /// The stored settings, and why they are not used if they cannot be.
    pub fn load(dir: &Path) -> (Self, Option<String>) {
        let read = match std::fs::read(Self::file(dir)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => Err(e.to_string()),
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| e.to_string())
                .and_then(Self::checked),
        };
        match read {
            Ok(s) => (s, None),
            Err(e) => {
                let why = format!("The settings could not be read, so the defaults apply: {e}");
                (Self::default(), Some(why))
            }
        }
    }

    /// Tidies up what was typed, or says what is wrong with it.
    pub fn checked(mut self) -> Result<Self, String> {
        self.chrome = self.chrome.filter(|p| !p.as_os_str().is_empty());
        if let Some(p) = &self.chrome
            && !(p.is_absolute() && p.is_file())
        {
            return Err(format!("There is no file {}", p.display()));
        }
        self.history_days = self.history_days.min(3650);
        let hosts = std::mem::take(&mut self.private_hosts);
        for h in hosts {
            let h = h.trim().to_ascii_lowercase();
            if h.is_empty() || self.private_hosts.contains(&h) {
                continue;
            }
            if h.contains(['/', '*', '@']) || h.contains(char::is_whitespace) {
                return Err(format!("{h:?} is not a host name such as dev.example.com"));
            }
            self.private_hosts.push(h);
        }
        Ok(self)
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&serde_json::to_vec_pretty(self)?)?;
        tmp.persist(Self::file(dir)).map_err(|e| e.error)?;
        Ok(())
    }

    /// Whether the engine would be the same with `other`.
    pub fn same_engine(&self, other: &Self) -> bool {
        let other = Self {
            beta_builds: self.beta_builds,
            language: self.language,
            ..other.clone()
        };
        *self == other
    }

    pub fn engine(&self) -> EngineConfig {
        EngineConfig {
            executable: self
                .chrome
                .clone()
                .or_else(|| std::env::var_os("AIRLOCK_CHROME").map(PathBuf::from)),
            private_hosts: self.private_hosts.clone(),
            block_trackers: self.block_trackers,
            history_days: self.history_days,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_and_bad_ones_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()), (Settings::default(), None));
        let s = Settings {
            private_hosts: vec![" Dev.Local ".into(), "dev.local".into(), "".into()],
            block_trackers: false,
            chrome: Some("".into()),
            history_days: 7,
            beta_builds: true,
            language: Some(Lang::Ar),
        };
        assert!(s.same_engine(&Settings {
            beta_builds: false,
            language: None,
            ..s.clone()
        }));
        assert!(!s.same_engine(&Settings {
            history_days: 8,
            ..s.clone()
        }));
        let s = s.checked().unwrap();
        assert_eq!(s.private_hosts, ["dev.local"]);
        assert_eq!(s.chrome, None);
        s.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), (s, None));

        let later = r#"{"historyDays":7,"language":"xx"}"#;
        std::fs::write(Settings::file(dir.path()), later).unwrap();
        let (s, why) = Settings::load(dir.path());
        assert_eq!((s.history_days, s.language, why), (7, None, None));

        for wrong in ["{", r#"{"privateHosts":["*"],"blockTrackers":false}"#] {
            std::fs::write(Settings::file(dir.path()), wrong).unwrap();
            let (s, why) = Settings::load(dir.path());
            assert!(s == Settings::default() && why.is_some());
        }
        let wrong = Settings {
            private_hosts: vec!["http://x/".into()],
            ..Default::default()
        };
        assert!(wrong.checked().is_err());
    }
}
