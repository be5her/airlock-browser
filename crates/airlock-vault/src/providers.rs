//! The AI providers a user has connected, and their keys.
//!
//! The list says everything but the keys. Each key has a file of its own, so that it is
//! only in memory while it is used, and names the address it was entered for: it is
//! given to no other.

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{Error, Result, Vault, create_private_dir, lock_index, random_id, remove_if_there};

/// The protocol a provider speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wire {
    /// Anthropic's Messages.
    Anthropic,
    /// OpenAI's Responses.
    Responses,
    /// Google's Interactions.
    Interactions,
    /// Chat Completions, which most other servers offer.
    Chat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// How much it can read at once, in tokens.
    #[serde(default)]
    pub window: Option<u64>,
    /// How much it can write at once.
    #[serde(default)]
    pub output: Option<u64>,
    /// Whether it can see pictures. `None` if the provider does not say.
    #[serde(default)]
    pub sees: Option<bool>,
}

/// What was spent in one month, as far as the prices are known.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    /// Such as "2026-05".
    pub month: String,
    pub usd: f64,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub wire: Wire,
    /// Where it is, without the paths of the protocol.
    pub url: String,
    /// The models the user wants to choose from.
    pub models: Vec<Model>,
    /// The last characters of the key, to tell keys apart. Empty for a short key, and `None`
    /// without one.
    #[serde(default)]
    pub key_end: Option<String>,
    pub created: u64,
    #[serde(default)]
    pub spent: Option<Spent>,
}

/// One model of one provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Choice {
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Providers {
    pub list: Vec<Provider>,
    /// The model of new tasks.
    pub model: Option<Choice>,
    /// What to offer when a provider fails.
    pub fallback: Option<Choice>,
}

impl Providers {
    pub fn get(&self, id: &str) -> Option<&Provider> {
        self.list.iter().find(|p| p.id == id)
    }

    pub fn model(&self, c: &Choice) -> Option<&Model> {
        self.get(&c.provider)?
            .models
            .iter()
            .find(|m| m.id == c.model)
    }

    /// Lets go of choices that no longer exist. New tasks always have a model as long
    /// as there is one.
    fn tidy(&mut self) {
        for c in [&mut self.model, &mut self.fallback] {
            let gone = c.as_ref().is_some_and(|c| {
                let mut all = self.list.iter().filter(|p| p.id == c.provider);
                !all.any(|p| p.models.iter().any(|m| m.id == c.model))
            });
            if gone {
                *c = None;
            }
        }
        if self.model.is_none() {
            self.model = self.list.iter().find_map(|p| {
                Some(Choice {
                    provider: p.id.clone(),
                    model: p.models.first()?.id.clone(),
                })
            });
        }
    }
}

/// A key as it is stored.
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct Sealed {
    url: String,
    key: String,
}

const LIST: &str = "providers";

/// Enough to tell keys apart, and nothing of a key so short that it would give it away.
fn end_of(key: &str) -> String {
    let all: Vec<char> = key.chars().collect();
    match all.len() {
        n @ 16.. => all[n - 4..].iter().collect(),
        _ => String::new(),
    }
}

impl Vault {
    pub fn providers(&self) -> Result<Providers> {
        let path = self.dir.join(LIST);
        match self.read_sealed(&path, LIST)? {
            Some(raw) => serde_json::from_slice(&raw)
                .map_err(|_| Error::Damaged("the list of AI providers".into())),
            None => Ok(Providers::default()),
        }
    }

    /// Changes the list. The ids in it stay the vault's business.
    pub fn edit_providers<T>(&self, change: impl FnOnce(&mut Providers) -> T) -> Result<T> {
        let _guard = lock_index(&self.dir)?;
        let mut all = self.providers()?;
        let done = change(&mut all);
        all.tidy();
        self.write_providers(&all)?;
        Ok(done)
    }

    fn write_providers(&self, all: &Providers) -> Result<()> {
        let raw = serde_json::to_vec(all).expect("serialisable");
        self.write_sealed(&self.dir.join(LIST), LIST, &raw)
    }

    /// Adds a provider, or changes the one with the same id. `key` is `None` to keep the
    /// one there is, which only works while the address stays the same.
    pub fn set_provider(&self, mut p: Provider, key: Option<&str>) -> Result<Provider> {
        let _guard = lock_index(&self.dir)?;
        let mut all = self.providers()?;
        let old = all.list.iter().position(|o| o.id == p.id);
        match old {
            Some(i) => {
                p.created = all.list[i].created;
                p.spent = all.list[i].spent.clone();
                p.key_end = all.list[i].key_end.clone();
                if all.list[i].url != p.url && key.is_none() {
                    // The key was entered for another address.
                    remove_if_there(&self.key_path(&p.id))?;
                    p.key_end = None;
                }
            }
            None => {
                p.id = random_id();
                p.created = crate::now();
                p.spent = None;
                p.key_end = None;
            }
        }
        if let Some(key) = key {
            create_private_dir(&self.dir.join("keys"))?;
            let path = self.key_path(&p.id);
            if key.is_empty() {
                remove_if_there(&path)?;
                p.key_end = None;
            } else {
                let sealed = Sealed {
                    url: p.url.clone(),
                    key: key.into(),
                };
                let raw = Zeroizing::new(serde_json::to_vec(&sealed).expect("serialisable"));
                self.write_sealed(&path, &format!("keys/{}", p.id), &raw)?;
                p.key_end = Some(end_of(key));
            }
        }
        match old {
            Some(i) => all.list[i] = p.clone(),
            None => all.list.push(p.clone()),
        }
        all.tidy();
        self.write_providers(&all)?;
        Ok(p)
    }

    /// The key of a provider, if it has one.
    pub fn provider_key(&self, p: &Provider) -> Result<Option<Zeroizing<String>>> {
        let path = self.key_path(&p.id);
        let damaged = || Error::Damaged(path.display().to_string());
        let Some(raw) = self.read_sealed(&path, &format!("keys/{}", p.id))? else {
            return Ok(None);
        };
        let s: Sealed = serde_json::from_slice(&raw).map_err(|_| damaged())?;
        if s.url != p.url {
            return Err(damaged());
        }
        Ok(Some(Zeroizing::new(s.key.clone())))
    }

    pub fn remove_provider(&self, id: &str) -> Result<()> {
        // First, since a key that nothing names would stay for good.
        remove_if_there(&self.key_path(&clean(id)))?;
        self.edit_providers(|all| all.list.retain(|p| p.id != id))
    }

    fn key_path(&self, id: &str) -> std::path::PathBuf {
        self.dir.join("keys").join(clean(id))
    }
}

/// An id as part of a path.
pub(crate) fn clean(id: &str) -> String {
    id.chars().filter(char::is_ascii_alphanumeric).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::memory_keys;

    fn provider(url: &str) -> Provider {
        Provider {
            id: String::new(),
            name: "Mine".into(),
            wire: Wire::Chat,
            url: url.into(),
            models: vec![model("small"), model("large")],
            key_end: None,
            created: 0,
            spent: None,
        }
    }

    fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            name: id.into(),
            window: None,
            output: None,
            sees: None,
        }
    }

    #[test]
    fn a_key_is_sealed_and_belongs_to_its_address() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        let key = "sk-test-0123456789-Rk4Q";
        let mut p = v
            .set_provider(provider("https://a.example"), Some(key))
            .unwrap();
        assert_eq!(p.key_end.as_deref(), Some("Rk4Q"));
        assert_eq!(v.provider_key(&p).unwrap().unwrap().as_str(), key);
        for f in walk(dir.path()) {
            let raw = std::fs::read(&f).unwrap();
            assert!(!raw.windows(8).any(|w| w == b"sk-test-"), "{f:?}");
        }
        assert!(
            !serde_json::to_string(&v.providers().unwrap())
                .unwrap()
                .contains("sk-test")
        );

        // A change that leaves the address alone keeps the key.
        p.name = "Renamed".into();
        let p = v.set_provider(p, None).unwrap();
        assert!(v.provider_key(&p).unwrap().is_some());
        // Under another address it would go to a stranger.
        let moved = Provider {
            url: "https://b.example".into(),
            ..p.clone()
        };
        assert!(v.provider_key(&moved).is_err());
        let p = v.set_provider(moved, None).unwrap();
        assert!(v.provider_key(&p).unwrap().is_none() && p.key_end.is_none());

        v.set_provider(p.clone(), Some(key)).unwrap();
        v.remove_provider(&p.id).unwrap();
        assert!(v.providers().unwrap().list.is_empty());
        assert!(v.provider_key(&p).unwrap().is_none());
    }

    #[test]
    fn a_short_key_is_not_shown_in_part() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        let p = v.set_provider(provider("https://a.example"), Some("local"));
        // Not `None`, since there is a key.
        assert_eq!(p.unwrap().key_end.as_deref(), Some(""));
    }

    #[test]
    fn choices_follow_what_there_is() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        let p = v.set_provider(provider("https://a.example"), None).unwrap();
        let choice = |m: &str| {
            Some(Choice {
                provider: p.id.clone(),
                model: m.into(),
            })
        };
        assert_eq!(v.providers().unwrap().model, choice("small"));
        v.edit_providers(|all| (all.model, all.fallback) = (choice("large"), choice("small")))
            .unwrap();
        let mut fewer = p.clone();
        fewer.models.retain(|m| m.id == "small");
        v.set_provider(fewer, None).unwrap();
        let all = v.providers().unwrap();
        assert_eq!(
            (all.model, all.fallback),
            (choice("small"), choice("small"))
        );
        v.remove_provider(&p.id).unwrap();
        assert_eq!(v.providers().unwrap(), Providers::default());
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let all = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path());
        all.flat_map(|p| if p.is_dir() { walk(&p) } else { vec![p] })
            .collect()
    }
}
