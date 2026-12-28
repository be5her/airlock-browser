//! Encrypted store for signed-in browser state.
//!
//! Layout of the vault directory:
//! - `vault.json`: format version and a random vault id. Nothing secret.
//! - `index`: sealed list of accounts.
//! - `accounts/<id>`: sealed browser state of one account.
//! - `accounts/<id>.lock`: held by whichever process has the account open.
//!
//! Everything sealed uses XChaCha20-Poly1305 with a fresh random nonce. The vault id
//! and the file's own name are authenticated along with it, so files cannot be swapped
//! between accounts or vaults. The key lives in the operating system's credential store.

mod site;

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
pub use site::{covers, parse_site, site_of};
use zeroize::Zeroizing;

const FORMAT: u32 = 1;
const MAGIC: &[u8; 4] = b"ALK1";
const NONCE: usize = 24;

pub type Key = Zeroizing<[u8; 32]>;
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no account named {0:?}")]
    NotFound(String),
    #[error("an account named {0:?} already exists")]
    Exists(String),
    #[error("account {0:?} is open elsewhere")]
    InUse(String),
    #[error("{0:?} is not a valid account name: use 1 to 40 letters, digits, or . _ - @")]
    BadAlias(String),
    #[error("{0:?} cannot be used as a site: {1}")]
    BadSite(String, String),
    #[error(
        "the vault's key is missing from the system credential store; the accounts in {0} cannot be opened without it"
    )]
    KeyMissing(PathBuf),
    #[error("{0} is damaged or belongs to another vault")]
    Damaged(String),
    #[error("the vault was written by a newer version of Airlock")]
    TooNew,
    #[error("system credential store: {0}")]
    KeyStore(String),
    #[error("vault storage: {0}")]
    Io(#[from] io::Error),
}

/// Where the vault's key is kept.
pub trait KeyStore: Send + Sync {
    fn load(&self, vault_id: &str) -> Result<Option<Key>>;
    fn store(&self, vault_id: &str, key: &Key) -> Result<()>;
}

/// Windows Credential Manager, macOS Keychain, or the Linux secret service.
pub struct OsKeyStore;

impl OsKeyStore {
    fn entry(vault_id: &str) -> Result<keyring::Entry> {
        keyring::Entry::new("airlock-vault", vault_id).map_err(|e| Error::KeyStore(e.to_string()))
    }
}

impl KeyStore for OsKeyStore {
    fn load(&self, vault_id: &str) -> Result<Option<Key>> {
        match Self::entry(vault_id)?.get_secret() {
            Ok(v) => {
                let v = Zeroizing::new(v);
                let key: [u8; 32] = v
                    .as_slice()
                    .try_into()
                    .map_err(|_| Error::KeyStore("the stored key has the wrong size".into()))?;
                Ok(Some(Zeroizing::new(key)))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Error::KeyStore(e.to_string())),
        }
    }

    fn store(&self, vault_id: &str, key: &Key) -> Result<()> {
        Self::entry(vault_id)?
            .set_secret(&key[..])
            .map_err(|e| Error::KeyStore(e.to_string()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub alias: String,
    /// Where a session starts unless told otherwise.
    pub home: String,
    /// Sites the account may be used on, subdomains included.
    pub sites: Vec<String>,
    pub created: u64,
    /// When browser state was last written. `None` until the first sign-in.
    pub saved: Option<u64>,
}

impl Account {
    pub fn covers(&self, host: &str) -> bool {
        covers(&self.sites, host)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    accounts: Vec<Account>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: u32,
    id: String,
}

pub struct Vault {
    dir: PathBuf,
    id: String,
    cipher: XChaCha20Poly1305,
}

/// Exclusive use of one account, across processes. Ends when released or dropped.
pub struct Lease {
    pub account: Account,
    vault: Arc<Vault>,
    lock: File,
    released: AtomicBool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn random_id() -> String {
    rand::random::<[u8; 16]>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn check_alias(alias: &str) -> Result<()> {
    let ok = (1..=40).contains(&alias.len())
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b));
    ok.then_some(())
        .ok_or_else(|| Error::BadAlias(alias.to_string()))
}

impl Vault {
    /// Whether a vault has been created in `dir`.
    pub fn exists(dir: &Path) -> bool {
        dir.join("vault.json").exists()
    }

    /// Opens the vault in `dir`, creating it on first use.
    pub fn open(dir: impl Into<PathBuf>, keys: &dyn KeyStore) -> Result<Arc<Self>> {
        let dir = dir.into();
        create_private_dir(&dir)?;
        create_private_dir(&dir.join("accounts"))?;
        let _guard = lock_index(&dir)?;
        let path = dir.join("vault.json");
        let (id, key) = match fs::read(&path) {
            Ok(raw) => {
                let h: Header = serde_json::from_slice(&raw)
                    .map_err(|_| Error::Damaged(path.display().to_string()))?;
                if h.format > FORMAT {
                    return Err(Error::TooNew);
                }
                // Making a new key here would orphan every sealed account.
                let key = keys
                    .load(&h.id)?
                    .ok_or_else(|| Error::KeyMissing(dir.clone()))?;
                (h.id, key)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let id = random_id();
                let key: Key = Zeroizing::new(rand::random());
                keys.store(&id, &key)?;
                let h = Header {
                    format: FORMAT,
                    id: id.clone(),
                };
                write_atomic(&path, &serde_json::to_vec(&h).expect("serialisable"))?;
                (id, key)
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Arc::new(Self {
            cipher: XChaCha20Poly1305::new((&*key).into()),
            dir,
            id,
        }))
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        Ok(self.read_index()?.accounts)
    }

    pub fn account(&self, alias: &str) -> Result<Account> {
        self.read_index()?
            .accounts
            .into_iter()
            .find(|a| a.alias.eq_ignore_ascii_case(alias))
            .ok_or_else(|| Error::NotFound(alias.to_string()))
    }

    pub fn add(&self, alias: &str, home: &str, sites: Vec<String>) -> Result<Account> {
        check_alias(alias)?;
        let account = Account {
            id: random_id(),
            alias: alias.to_string(),
            home: home.to_string(),
            sites,
            created: now(),
            saved: None,
        };
        self.edit(|ix| {
            if ix
                .accounts
                .iter()
                .any(|a| a.alias.eq_ignore_ascii_case(alias))
            {
                return Err(Error::Exists(alias.to_string()));
            }
            ix.accounts.push(account.clone());
            Ok(())
        })?;
        Ok(account)
    }

    pub fn set_sites(&self, alias: &str, sites: Vec<String>) -> Result<()> {
        let id = self.account(alias)?.id;
        self.edit(|ix| {
            if let Some(a) = ix.accounts.iter_mut().find(|a| a.id == id) {
                a.sites = sites;
            }
            Ok(())
        })
    }

    /// Deletes an account and its stored state. Fails while it is open.
    pub fn remove(self: &Arc<Self>, alias: &str) -> Result<()> {
        let lease = self.lease(alias)?;
        let id = &lease.account.id;
        self.edit(|ix| {
            ix.accounts.retain(|a| a.id != *id);
            Ok(())
        })?;
        remove_if_there(&self.state_path(id))?;
        let lock = self.lock_path(id);
        drop(lease);
        let _ = remove_if_there(&lock);
        Ok(())
    }

    /// Claims an account for one session.
    pub fn lease(self: &Arc<Self>, alias: &str) -> Result<Lease> {
        let account = self.account(alias)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.lock_path(&account.id))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Error::InUse(account.alias)),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        // It may have been removed or changed before we got the lock.
        let account = self.account(alias)?;
        Ok(Lease {
            account,
            vault: self.clone(),
            lock,
            released: AtomicBool::new(false),
        })
    }

    fn state_path(&self, id: &str) -> PathBuf {
        self.dir.join("accounts").join(id)
    }

    fn lock_path(&self, id: &str) -> PathBuf {
        self.dir.join("accounts").join(format!("{id}.lock"))
    }

    fn read_index(&self) -> Result<Index> {
        match self.read_sealed(&self.dir.join("index"), "index")? {
            Some(raw) => {
                serde_json::from_slice(&raw).map_err(|_| Error::Damaged("the account list".into()))
            }
            None => Ok(Index::default()),
        }
    }

    fn edit(&self, change: impl FnOnce(&mut Index) -> Result<()>) -> Result<()> {
        let _guard = lock_index(&self.dir)?;
        let mut ix = self.read_index()?;
        change(&mut ix)?;
        let raw = serde_json::to_vec(&ix).expect("serialisable");
        self.write_sealed(&self.dir.join("index"), "index", &raw)
    }

    fn aad(&self, name: &str) -> Vec<u8> {
        format!("airlock/{FORMAT}/{}/{name}", self.id).into_bytes()
    }

    fn write_sealed(&self, path: &Path, name: &str, data: &[u8]) -> Result<()> {
        let nonce: [u8; NONCE] = rand::random();
        let sealed = self
            .cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: data,
                    aad: &self.aad(name),
                },
            )
            .map_err(|_| Error::Damaged(name.to_string()))?;
        write_atomic(path, &[&MAGIC[..], &nonce, &sealed].concat())
    }

    fn read_sealed(&self, path: &Path, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let raw = match fs::read(path) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let damaged = || Error::Damaged(path.display().to_string());
        let body = raw.strip_prefix(MAGIC).ok_or_else(damaged)?;
        let (nonce, sealed) = body.split_at_checked(NONCE).ok_or_else(damaged)?;
        self.cipher
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: sealed,
                    aad: &self.aad(name),
                },
            )
            .map(|v| Some(Zeroizing::new(v)))
            .map_err(|_| damaged())
    }
}

impl Lease {
    /// The stored browser state, if the account was ever signed in.
    pub fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let id = &self.account.id;
        self.vault.read_sealed(&self.vault.state_path(id), id)
    }

    /// Frees the account for others now, whoever still holds a reference to this.
    pub fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        let _ = self.lock.unlock();
    }

    pub fn store(&self, state: &[u8]) -> Result<()> {
        if self.released.load(Ordering::SeqCst) {
            return Err(Error::InUse(self.account.alias.clone()));
        }
        let id = &self.account.id;
        self.vault
            .write_sealed(&self.vault.state_path(id), id, state)?;
        self.vault.edit(|ix| {
            if let Some(a) = ix.accounts.iter_mut().find(|a| a.id == *id) {
                a.saved = Some(now());
            }
            Ok(())
        })
    }
}

fn lock_index(dir: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("index.lock"))?;
    f.lock()?;
    Ok(f)
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Readers see either the old file or the new one, never a torn write.
fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().expect("vault files have a parent");
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    let mut tmp = tmp.into_temp_path();
    // Windows refuses to replace a file while a virus scanner has it open.
    for attempt in 0.. {
        match tmp.persist(path) {
            Ok(()) => break,
            Err(e) if attempt < 20 && e.error.kind() == io::ErrorKind::PermissionDenied => {
                tmp = e.path;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => return Err(e.error.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct MemoryKeys(Mutex<HashMap<String, [u8; 32]>>);

    impl KeyStore for MemoryKeys {
        fn load(&self, id: &str) -> Result<Option<Key>> {
            Ok(self.0.lock().unwrap().get(id).map(|k| Zeroizing::new(*k)))
        }
        fn store(&self, id: &str, key: &Key) -> Result<()> {
            self.0.lock().unwrap().insert(id.into(), **key);
            Ok(())
        }
    }

    fn sites() -> Vec<String> {
        vec!["example.com".into()]
    }

    #[test]
    fn state_survives_reopening_and_is_unreadable_on_disk() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let v = Vault::open(dir.path(), &keys).unwrap();
        v.add("work", "https://example.com/", sites()).unwrap();
        assert!(v.account("WORK").unwrap().saved.is_none());
        v.lease("work").unwrap().store(b"cookie=TOPSECRET").unwrap();
        drop(v);

        let v = Vault::open(dir.path(), &keys).unwrap();
        let l = v.lease("work").unwrap();
        assert_eq!(&l.load().unwrap().unwrap()[..], b"cookie=TOPSECRET");
        assert!(l.account.saved.is_some());
        let mut files = 0;
        for d in [dir.path().to_path_buf(), dir.path().join("accounts")] {
            for f in fs::read_dir(d).unwrap().flatten() {
                if f.path().is_file() && !f.path().to_string_lossy().ends_with(".lock") {
                    let raw = fs::read(f.path()).unwrap();
                    let text = String::from_utf8_lossy(&raw).to_string();
                    assert!(!text.contains("TOPSECRET") && !text.contains("work"));
                    assert!(!text.contains("example.com"));
                    files += 1;
                }
            }
        }
        assert_eq!(files, 3);
    }

    #[test]
    fn tampering_swapping_and_lost_keys_are_detected() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let v = Vault::open(dir.path(), &keys).unwrap();
        let a = v.add("a", "https://example.com/", sites()).unwrap();
        let b = v.add("b", "https://example.com/", sites()).unwrap();
        for alias in ["a", "b"] {
            v.lease(alias).unwrap().store(alias.as_bytes()).unwrap();
        }
        fs::copy(v.state_path(&a.id), v.state_path(&b.id)).unwrap();
        assert!(matches!(
            v.lease("b").unwrap().load(),
            Err(Error::Damaged(_))
        ));
        let mut raw = fs::read(v.state_path(&a.id)).unwrap();
        *raw.last_mut().unwrap() ^= 1;
        fs::write(v.state_path(&a.id), raw).unwrap();
        assert!(matches!(
            v.lease("a").unwrap().load(),
            Err(Error::Damaged(_))
        ));
        let lost = Vault::open(dir.path(), &MemoryKeys::default());
        assert!(matches!(lost, Err(Error::KeyMissing(_))));
    }

    #[test]
    fn an_account_has_one_user_at_a_time() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let v = Vault::open(dir.path(), &keys).unwrap();
        v.add("a", "https://example.com/", sites()).unwrap();
        assert!(matches!(
            v.add("A", "https://example.com/", sites()),
            Err(Error::Exists(_))
        ));
        let other = Vault::open(dir.path(), &keys).unwrap();
        let held = v.lease("a").unwrap();
        assert!(matches!(other.lease("a"), Err(Error::InUse(_))));
        assert!(matches!(other.remove("a"), Err(Error::InUse(_))));
        held.release();
        assert!(held.store(b"late").is_err());
        other.remove("a").unwrap();
        assert!(matches!(v.lease("a"), Err(Error::NotFound(_))));
        assert_eq!(
            fs::read_dir(dir.path().join("accounts")).unwrap().count(),
            0
        );
        for bad in ["", "a b", "../x", &"x".repeat(41)] {
            assert!(matches!(
                v.add(bad, "https://example.com/", sites()),
                Err(Error::BadAlias(_))
            ));
        }
    }

    #[test]
    fn concurrent_edits_do_not_lose_accounts() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Vault::open(dir.path(), &keys).unwrap();
        std::thread::scope(|s| {
            for i in 0..8 {
                let (dir, keys) = (dir.path(), &keys);
                s.spawn(move || {
                    let v = Vault::open(dir, keys).unwrap();
                    v.add(&format!("a{i}"), "https://example.com/", sites())
                        .unwrap();
                });
            }
        });
        let v = Vault::open(dir.path(), &keys).unwrap();
        assert_eq!(v.accounts().unwrap().len(), 8);
    }
}
