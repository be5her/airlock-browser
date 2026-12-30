//! Encrypted store for signed-in browser state, the keys of AI providers and what was
//! said and done.
//!
//! Layout of the vault directory:
//! - `vault.json`: format version and a random vault id. Nothing secret.
//! - `index`: sealed list of accounts.
//! - `accounts/<id>`: sealed browser state of one account.
//! - `accounts/<id>.prev`: the same from before the last session that changed it.
//! - `accounts/<id>.login`: sealed name and password, if the user stored them.
//! - `accounts/<id>.lock`: held by whichever process has the account open.
//! - `providers`: sealed list of the AI providers, without their keys.
//! - `keys/<id>`: sealed key of one provider, and the address it was entered for.
//! - `talks/<id>` and `talks/<id>.head`: sealed conversation of one task given in the
//!   app, and what lists show of it.
//! - `history/`: what agents did, see `journal`.
//!
//! Everything sealed uses XChaCha20-Poly1305 with a fresh random nonce. The vault id
//! and the file's own name are authenticated along with it, so files cannot be swapped
//! between accounts or vaults. The key is random and is itself kept in `vault.json`,
//! sealed with another one that lives in the operating system's credential store. What
//! protects the vault can therefore change without rewriting every file. With a
//! passphrase that other key is derived from both, so neither is enough alone.

pub mod journal;
pub mod providers;
mod site;
mod talks;

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
pub use site::{covers, parse_site, site_of};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const FORMAT: u32 = 1;
const MAGIC: &[u8; 4] = b"ALK1";
const NONCE: usize = 24;
pub const MIN_PASSPHRASE: usize = 8;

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
    #[error("the account still needs {0}: {1}")]
    SiteNeeded(String, String),
    #[error(
        "the vault's key is missing from the system credential store; the accounts in {0} cannot be opened without it"
    )]
    KeyMissing(PathBuf),
    #[error("{0} is damaged or belongs to another vault")]
    Damaged(String),
    #[error("the vault is locked")]
    Locked,
    #[error("that is not the vault's passphrase")]
    WrongPassphrase,
    #[error("a passphrase needs at least {MIN_PASSPHRASE} characters")]
    ShortPassphrase,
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
    fn forget(&self, vault_id: &str) -> Result<()>;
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

    fn forget(&self, vault_id: &str) -> Result<()> {
        match Self::entry(vault_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(Error::KeyStore(e.to_string())),
        }
    }
}

/// How much an agent may do with an account on its own.
/// Later ones are stricter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Guard {
    /// The user is asked before anything sensitive.
    #[default]
    Sensitive,
    /// The user is asked before anything that changes data.
    EveryChange,
    /// Nothing that changes data gets through.
    ReadOnly,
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
    #[serde(default)]
    pub guard: Guard,
    /// Host for which a name and password are stored.
    #[serde(default)]
    pub login: Option<String>,
}

/// What signs an account in again. Kept apart from the account list, so that it is
/// only in memory while it is used.
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Login {
    /// The page that asks for it. It is given to no other host.
    pub url: String,
    pub user: String,
    pub password: String,
    /// Key of an authenticator app.
    pub totp: Option<String>,
}

impl Account {
    pub fn covers(&self, host: &str) -> bool {
        covers(&self.sites, host)
    }

    /// Whether a cookie of this domain is sent to one of the account's sites. A
    /// leading dot means that subdomains get it too.
    pub fn covers_cookie(&self, domain: &str) -> bool {
        match domain.strip_prefix('.') {
            Some(d) => {
                let wide = [d.to_ascii_lowercase()];
                self.covers(d) || self.sites.iter().any(|s| covers(&wide, s))
            }
            None => self.covers(domain),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    accounts: Vec<Account>,
    /// A history has been started, so there has to be one.
    #[serde(default)]
    history: bool,
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: u32,
    id: String,
    /// Name of the outer key in the key store, if it is not the id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slot: Option<String>,
    /// The vault's key, sealed, as hex.
    #[serde(default)]
    key: String,
    /// Present when a passphrase is needed as well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kdf: Option<Kdf>,
}

impl Header {
    fn slot(&self) -> &str {
        self.slot.as_deref().unwrap_or(&self.id)
    }
}

/// Argon2id parameters.
#[derive(Clone, Serialize, Deserialize)]
struct Kdf {
    salt: String,
    memory_kib: u32,
    passes: u32,
}

impl Kdf {
    fn fresh() -> Self {
        Self {
            salt: to_hex(&rand::random::<[u8; 16]>()),
            memory_kib: 64 * 1024,
            passes: 3,
        }
    }

    /// Mixes the passphrase with the key from the credential store.
    fn derive(&self, key: &Key, passphrase: &str) -> Option<Key> {
        use argon2::{Algorithm, Argon2, Params, Version};
        // The header is not authenticated; don't let it ask for all the memory.
        if self.memory_kib > 1 << 20 || self.passes > 100 {
            return None;
        }
        let params = Params::new(self.memory_kib, self.passes, 1, Some(32)).ok()?;
        let kdf =
            Argon2::new_with_secret(&key[..], Algorithm::Argon2id, Version::V0x13, params).ok()?;
        let mut out: Key = Zeroizing::new([0; 32]);
        kdf.hash_password_into(passphrase.as_bytes(), &from_hex(&self.salt)?, &mut out[..])
            .ok()?;
        Some(out)
    }
}

pub struct Vault {
    dir: PathBuf,
    id: String,
    key: Key,
    cipher: XChaCha20Poly1305,
    keys: Arc<dyn KeyStore>,
}

/// Exclusive use of one account, across processes. Ends when released or dropped.
pub struct Lease {
    pub account: Account,
    vault: Arc<Vault>,
    /// Whether this lease has put the state it found aside.
    kept: AtomicBool,
    /// The lock file, until released. Held for the length of every write, so the
    /// account cannot change hands halfway through one.
    lock: Mutex<Option<File>>,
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

fn dedup(sites: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    sites.retain(|s| seen.insert(s.clone()));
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

    /// Whether opening the vault in `dir` takes a passphrase.
    pub fn is_locked(dir: &Path) -> Result<bool> {
        match read_header(&dir.join("vault.json")) {
            Ok(h) => Ok(h.kdf.is_some()),
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Opens the vault in `dir`, creating it on first use.
    pub fn open(
        dir: impl Into<PathBuf>,
        keys: &Arc<dyn KeyStore>,
        passphrase: Option<&str>,
    ) -> Result<Arc<Self>> {
        let dir = dir.into();
        create_private_dir(&dir)?;
        create_private_dir(&dir.join("accounts"))?;
        let _guard = lock_index(&dir)?;
        let path = dir.join("vault.json");
        let (id, key) = match read_header(&path) {
            Ok(h) => {
                let key = unwrap_key(&h, &dir, &**keys, passphrase)?;
                (h.id, key)
            }
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
                // Files without a header were sealed with a key we cannot name. An
                // index alone is left by a crash further down.
                if has_content(&dir)? || dir.join("history").exists() {
                    return Err(Error::Damaged(dir.display().to_string()));
                }
                let id = random_id();
                let key: Key = Zeroizing::new(rand::random());
                let outer: Key = Zeroizing::new(rand::random());
                keys.store(&id, &outer)?;
                let h = Header {
                    kdf: None,
                    slot: None,
                    format: FORMAT,
                    key: to_hex(&seal(&cipher(&outer), &aad(&id, "key"), &key[..])),
                    id: id.clone(),
                };
                // First, since from the header on a missing one is a sign of tampering.
                let v = Self {
                    cipher: cipher(&key),
                    key: key.clone(),
                    dir: dir.clone(),
                    id: id.clone(),
                    keys: keys.clone(),
                };
                v.write_index(&Index::default())?;
                write_atomic(&path, &serde_json::to_vec(&h).expect("serialisable"))?;
                (id, key)
            }
            Err(e) => return Err(e),
        };
        Ok(Arc::new(Self {
            cipher: cipher(&key),
            key,
            dir,
            id,
            keys: keys.clone(),
        }))
    }

    /// Sets, changes or (with `None`) removes the passphrase.
    pub fn set_passphrase(
        &self,
        keys: &dyn KeyStore,
        current: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        if new.is_some_and(|p| p.chars().count() < MIN_PASSPHRASE) {
            return Err(Error::ShortPassphrase);
        }
        let _guard = lock_index(&self.dir)?;
        let path = self.dir.join("vault.json");
        let mut h = read_header(&path)?;
        // Whoever finds the app unlocked must not be able to lock the user out.
        unwrap_key(&h, &self.dir, keys, current)?;
        // A new outer key, so that a copy of the old header opens nothing: not even
        // with the key store, and without the passphrase if there was none then. The
        // old key goes last, since a crash in between must not lose both.
        let old = h.slot().to_string();
        let slot = format!("{}-{}", h.id, &random_id()[..8]);
        let stored: Key = Zeroizing::new(rand::random());
        let mut outer = stored.clone();
        h.kdf = new.map(|_| Kdf::fresh());
        if let (Some(kdf), Some(p)) = (&h.kdf, new) {
            outer = kdf.derive(&outer, p).ok_or(Error::WrongPassphrase)?;
        }
        h.key = to_hex(&seal(&cipher(&outer), &aad(&h.id, "key"), &self.key[..]));
        h.slot = Some(slot.clone());
        keys.store(&slot, &stored)?;
        let written = write_atomic(&path, &serde_json::to_vec(&h).expect("serialisable"));
        let _ = keys.forget(if written.is_ok() { &old } else { &slot });
        written
    }

    /// The log of what agents did. Its key comes from the vault's, so that the
    /// passphrase protects both.
    pub fn journal(&self) -> Result<Arc<journal::Journal>> {
        let j = self.open_journal();
        if !self.read_index()?.history {
            self.edit(|ix| {
                if !ix.history {
                    j.create()?;
                    ix.history = true;
                }
                Ok(())
            })?;
        }
        Ok(j)
    }

    /// The same for reading. `None` if nothing was ever written.
    pub fn existing_journal(&self) -> Result<Option<Arc<journal::Journal>>> {
        let j = self.open_journal();
        // The account list may have been put back to one from before.
        Ok((self.read_index()?.history || j.was_there()?).then_some(j))
    }

    fn open_journal(&self) -> Arc<journal::Journal> {
        let mut h = Sha256::new();
        h.update(aad(&self.id, "history key"));
        h.update(&self.key[..]);
        let key: Key = Zeroizing::new(h.finalize().into());
        let dir = self.dir.join("history");
        journal::Journal::open(dir, self.id.clone(), &key, self.keys.clone())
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

    pub fn add(&self, alias: &str, home: &str, mut sites: Vec<String>) -> Result<Account> {
        check_alias(alias)?;
        dedup(&mut sites);
        let account = Account {
            id: random_id(),
            alias: alias.to_string(),
            home: home.to_string(),
            sites,
            created: now(),
            saved: None,
            guard: Guard::default(),
            login: None,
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

    /// Changes where an account may be used. Fails while it is open, since a running
    /// session would keep the old limits.
    pub fn set_sites(self: &Arc<Self>, alias: &str, mut sites: Vec<String>) -> Result<()> {
        let lease = self.lease(alias)?;
        let id = &lease.account.id;
        dedup(&mut sites);
        self.edit(|ix| {
            if let Some(a) = ix.accounts.iter_mut().find(|a| a.id == *id) {
                if let Some(h) = a.login.as_ref().filter(|h| !covers(&sites, h)) {
                    let why = "a password is stored for it, which has to be forgotten first";
                    return Err(Error::SiteNeeded(h.clone(), why.into()));
                }
                a.sites = sites;
            }
            Ok(())
        })
    }

    /// Changes what an agent may do with an account. A session that has it open has to
    /// be told.
    pub fn set_guard(&self, alias: &str, guard: Guard) -> Result<()> {
        self.edit(|ix| {
            let mut all = ix.accounts.iter_mut();
            let a = all.find(|a| a.alias.eq_ignore_ascii_case(alias));
            a.ok_or_else(|| Error::NotFound(alias.to_string()))?.guard = guard;
            Ok(())
        })
    }

    /// Stores what signs an account in again, or forgets it. `host` is that of the
    /// login's address.
    pub fn set_login(&self, alias: &str, login: Option<(&str, &Login)>) -> Result<()> {
        self.edit(|ix| {
            let mut all = ix.accounts.iter_mut();
            let a = all.find(|a| a.alias.eq_ignore_ascii_case(alias));
            let a = a.ok_or_else(|| Error::NotFound(alias.to_string()))?;
            let path = self.login_path(&a.id);
            match login {
                Some((host, l)) => {
                    if !a.covers(host) {
                        let why = "the account is not for this site".to_string();
                        return Err(Error::BadSite(host.to_string(), why));
                    }
                    let raw = Zeroizing::new(serde_json::to_vec(l).expect("serialisable"));
                    self.write_sealed(&path, &format!("{}/login", a.id), &raw)?;
                }
                None => remove_if_there(&path)?,
            }
            a.login = login.map(|(host, _)| host.to_string());
            Ok(())
        })
    }

    /// An account for reading only, whoever has it open.
    pub fn peek(self: &Arc<Self>, alias: &str) -> Result<Lease> {
        Ok(Lease {
            account: self.account(alias)?,
            vault: self.clone(),
            kept: AtomicBool::new(false),
            lock: Mutex::new(None),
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
        remove_if_there(&self.previous_path(id))?;
        remove_if_there(&self.login_path(id))?;
        let lock = self.lock_path(id);
        drop(lease);
        let _ = remove_if_there(&lock);
        Ok(())
    }

    /// Swaps an account's state with the one from before the last session that changed
    /// it. Returns false when there is none.
    pub fn undo(self: &Arc<Self>, alias: &str) -> Result<bool> {
        let lease = self.lease(alias)?;
        let id = &lease.account.id;
        let (now, before) = (self.state_path(id), self.previous_path(id));
        if self.read_sealed(&before, id)?.is_none() {
            return Ok(false);
        }
        let old = fs::read(&before)?;
        if let Ok(raw) = fs::read(&now) {
            write_atomic(&before, &raw)?;
        }
        write_atomic(&now, &old)?;
        Ok(true)
    }

    /// Claims an account for one session.
    pub fn lease(self: &Arc<Self>, alias: &str) -> Result<Lease> {
        let mut account = self.account(alias)?;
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
        // Before we got the lock it may have been changed, removed, or replaced by a
        // new account of the same name.
        let id = account.id;
        account = match self.account(alias) {
            Ok(a) if a.id == id => a,
            other => {
                drop(lock);
                let _ = remove_if_there(&self.lock_path(&id));
                return Err(match other {
                    Ok(a) => Error::InUse(a.alias),
                    Err(e) => e,
                });
            }
        };
        Ok(Lease {
            account,
            vault: self.clone(),
            kept: AtomicBool::new(false),
            lock: Mutex::new(Some(lock)),
        })
    }

    fn state_path(&self, id: &str) -> PathBuf {
        self.dir.join("accounts").join(id)
    }

    fn previous_path(&self, id: &str) -> PathBuf {
        self.dir.join("accounts").join(format!("{id}.prev"))
    }

    fn login_path(&self, id: &str) -> PathBuf {
        self.dir.join("accounts").join(format!("{id}.login"))
    }

    fn lock_path(&self, id: &str) -> PathBuf {
        self.dir.join("accounts").join(format!("{id}.lock"))
    }

    fn read_index(&self) -> Result<Index> {
        match self.read_sealed(&self.dir.join("index"), "index")? {
            Some(raw) => {
                serde_json::from_slice(&raw).map_err(|_| Error::Damaged("the account list".into()))
            }
            None => Err(Error::Damaged("the account list, which is gone,".into())),
        }
    }

    fn edit(&self, change: impl FnOnce(&mut Index) -> Result<()>) -> Result<()> {
        let _guard = lock_index(&self.dir)?;
        let mut ix = self.read_index()?;
        change(&mut ix)?;
        self.write_index(&ix)
    }

    fn write_index(&self, ix: &Index) -> Result<()> {
        let raw = Zeroizing::new(serde_json::to_vec(ix).expect("serialisable"));
        self.write_sealed(&self.dir.join("index"), "index", &raw)
    }

    fn write_sealed(&self, path: &Path, name: &str, data: &[u8]) -> Result<()> {
        let sealed = seal(&self.cipher, &aad(&self.id, name), data);
        write_atomic(path, &[&MAGIC[..], &sealed].concat())
    }

    fn read_sealed(&self, path: &Path, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let raw = match fs::read(path) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let damaged = || Error::Damaged(path.display().to_string());
        let body = raw.strip_prefix(MAGIC).ok_or_else(damaged)?;
        unseal(&self.cipher, &aad(&self.id, name), body)
            .map(|v| Some(Zeroizing::new(v)))
            .ok_or_else(damaged)
    }
}

impl Lease {
    /// The stored browser state, if the account was ever signed in.
    pub fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let id = &self.account.id;
        self.vault.read_sealed(&self.vault.state_path(id), id)
    }

    /// The stored name and password.
    pub fn login(&self) -> Result<Option<Login>> {
        let id = &self.account.id;
        let path = self.vault.login_path(id);
        let raw = self.vault.read_sealed(&path, &format!("{id}/login"))?;
        raw.map(|r| {
            serde_json::from_slice(&r).map_err(|_| Error::Damaged(path.display().to_string()))
        })
        .transpose()
    }

    /// Frees the account for others now, whoever still holds a reference to this.
    pub fn release(&self) {
        self.lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    pub fn store(&self, state: &[u8]) -> Result<()> {
        let held = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_none() {
            return Err(Error::InUse(self.account.alias.clone()));
        }
        let id = &self.account.id;
        if !self.kept.swap(true, Ordering::Relaxed)
            && let Ok(raw) = fs::read(self.vault.state_path(id))
        {
            write_atomic(&self.vault.previous_path(id), &raw)?;
        }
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

fn read_header(path: &Path) -> Result<Header> {
    let raw = fs::read(path)?;
    let damaged = || Error::Damaged(path.display().to_string());
    let h: Header = serde_json::from_slice(&raw).map_err(|_| damaged())?;
    match h.format {
        FORMAT => Ok(h),
        0 => Err(damaged()),
        _ => Err(Error::TooNew),
    }
}

fn unwrap_key(
    h: &Header,
    dir: &Path,
    keys: &dyn KeyStore,
    passphrase: Option<&str>,
) -> Result<Key> {
    // Making a new key here would orphan every sealed account.
    let mut outer = keys
        .load(h.slot())?
        .ok_or_else(|| Error::KeyMissing(dir.to_path_buf()))?;
    let wrong = || match &h.kdf {
        Some(_) => Error::WrongPassphrase,
        None => Error::Damaged(dir.join("vault.json").display().to_string()),
    };
    if let Some(kdf) = &h.kdf {
        let p = passphrase.ok_or(Error::Locked)?;
        outer = kdf.derive(&outer, p).ok_or_else(wrong)?;
    }
    let sealed = from_hex(&h.key).ok_or_else(wrong)?;
    let key = unseal(&cipher(&outer), &aad(&h.id, "key"), &sealed).ok_or_else(wrong)?;
    let key = Zeroizing::new(key);
    Ok(Zeroizing::new(
        key.as_slice().try_into().map_err(|_| wrong())?,
    ))
}

fn cipher(key: &Key) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new((&**key).into())
}

/// What a sealed file is authenticated as: its name within one vault.
fn aad(vault_id: &str, name: &str) -> Vec<u8> {
    format!("airlock/{FORMAT}/{vault_id}/{name}").into_bytes()
}

fn seal(cipher: &XChaCha20Poly1305, aad: &[u8], msg: &[u8]) -> Vec<u8> {
    let nonce: [u8; NONCE] = rand::random();
    let sealed = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg, aad })
        .expect("state is far smaller than the cipher's limit");
    [&nonce[..], &sealed].concat()
}

fn unseal(cipher: &XChaCha20Poly1305, aad: &[u8], raw: &[u8]) -> Option<Vec<u8>> {
    let (nonce, msg) = raw.split_at_checked(NONCE)?;
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg, aad })
        .ok()
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    s.as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect()
}

fn has_content(dir: &Path) -> io::Result<bool> {
    if dir.join("providers").exists() || dir.join("talks").exists() {
        return Ok(true);
    }
    let mut files = fs::read_dir(dir.join("accounts"))?.flatten();
    Ok(files.any(|f| !f.file_name().to_string_lossy().ends_with(".lock")))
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
    pub(crate) struct MemoryKeys(Mutex<HashMap<String, [u8; 32]>>);

    pub(crate) fn memory_keys() -> Arc<dyn KeyStore> {
        Arc::new(MemoryKeys::default())
    }

    impl KeyStore for MemoryKeys {
        fn load(&self, id: &str) -> Result<Option<Key>> {
            Ok(self.0.lock().unwrap().get(id).map(|k| Zeroizing::new(*k)))
        }
        fn store(&self, id: &str, key: &Key) -> Result<()> {
            self.0.lock().unwrap().insert(id.into(), **key);
            Ok(())
        }
        fn forget(&self, id: &str) -> Result<()> {
            self.0.lock().unwrap().remove(id);
            Ok(())
        }
    }

    #[test]
    fn a_passphrase_locks_the_vault() {
        let (dir, mem) = (
            tempfile::tempdir().unwrap(),
            Arc::new(MemoryKeys::default()),
        );
        let keys: Arc<dyn KeyStore> = mem.clone();
        let open = |p: Option<&str>| Vault::open(dir.path(), &keys, p);
        let v = open(None).unwrap();
        v.add("a", "https://example.com/", sites()).unwrap();
        let short = v.set_passphrase(&*keys, None, Some("short"));
        assert!(matches!(short, Err(Error::ShortPassphrase)));
        assert!(!Vault::is_locked(dir.path()).unwrap());
        let header = dir.path().join("vault.json");
        let before = fs::read(&header).unwrap();
        v.set_passphrase(&*keys, None, Some("correct horse"))
            .unwrap();
        // A copy of the vault from before the passphrase is of no use now.
        let after = fs::read(&header).unwrap();
        fs::write(&header, before).unwrap();
        assert!(matches!(open(None), Err(Error::KeyMissing(_))));
        fs::write(&header, after).unwrap();
        assert_eq!(mem.0.lock().unwrap().len(), 1);
        // Whoever has it open already keeps working.
        assert_eq!(v.accounts().unwrap().len(), 1);
        assert!(Vault::is_locked(dir.path()).unwrap());
        assert!(matches!(open(None), Err(Error::Locked)));
        assert!(matches!(open(Some("wrong")), Err(Error::WrongPassphrase)));
        let v = open(Some("correct horse")).unwrap();
        assert_eq!(v.accounts().unwrap().len(), 1);
        let wrong = v.set_passphrase(&*keys, Some("wrong"), None);
        assert!(matches!(wrong, Err(Error::WrongPassphrase)));
        v.set_passphrase(&*keys, Some("correct horse"), None)
            .unwrap();
        assert_eq!(open(None).unwrap().accounts().unwrap().len(), 1);
    }

    #[test]
    fn a_session_can_be_undone() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        v.add("a", "https://example.com/", sites()).unwrap();
        v.lease("a").unwrap().store(b"mine").unwrap();
        assert!(!v.undo("a").unwrap());
        let l = v.lease("a").unwrap();
        l.store(b"half").unwrap();
        l.store(b"theirs").unwrap();
        assert!(matches!(v.undo("a"), Err(Error::InUse(_))));
        drop(l);
        for want in [&b"mine"[..], b"theirs"] {
            assert!(v.undo("a").unwrap());
            assert_eq!(&v.lease("a").unwrap().load().unwrap().unwrap()[..], want);
        }
        v.remove("a").unwrap();
        assert_eq!(
            fs::read_dir(dir.path().join("accounts")).unwrap().count(),
            0
        );
        // Accounts without a list or a header belong to a vault that was lost.
        fs::write(dir.path().join("accounts/x"), "sealed").unwrap();
        fs::remove_file(dir.path().join("index")).unwrap();
        fs::remove_file(dir.path().join("vault.json")).unwrap();
        assert!(matches!(
            Vault::open(dir.path(), &keys, None),
            Err(Error::Damaged(_))
        ));
    }

    fn sites() -> Vec<String> {
        vec!["example.com".into()]
    }

    #[test]
    fn state_survives_reopening_and_is_unreadable_on_disk() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        v.add("work", "https://example.com/", sites()).unwrap();
        assert!(v.account("WORK").unwrap().saved.is_none());
        v.lease("work").unwrap().store(b"cookie=TOPSECRET").unwrap();
        drop(v);

        let v = Vault::open(dir.path(), &keys, None).unwrap();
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
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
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
        let lost = Vault::open(dir.path(), &memory_keys(), None);
        assert!(matches!(lost, Err(Error::KeyMissing(_))));
        // Losing the header must not start a second vault on top of the first.
        fs::remove_file(dir.path().join("vault.json")).unwrap();
        let headless = Vault::open(dir.path(), &keys, None);
        assert!(matches!(headless, Err(Error::Damaged(_))));
    }

    #[test]
    fn deleting_the_history_with_its_only_witness_shows() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        assert!(v.existing_journal().unwrap().is_none());
        drop(v.journal().unwrap().start("x").unwrap());
        assert!(v.existing_journal().unwrap().is_some());
        drop(v);
        fs::remove_dir_all(dir.path().join("history")).unwrap();
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        let j = v.existing_journal().unwrap().unwrap();
        assert!(j.books().unwrap().trouble.is_some());
        drop(j.start("y").unwrap());

        // Nor do earlier copies of everything pass for how it is now, not even those
        // from before there was any.
        let there = || v.existing_journal().unwrap().unwrap().books().unwrap();
        v.journal().unwrap().delete(None).unwrap();
        assert!(there().trouble.is_none());
        let h = |f: &str| dir.path().join("history").join(f);
        let old = ["head", "index"].map(|f| (f, fs::read(h(f)).unwrap()));
        drop(j.start("z").unwrap());
        assert!(there().trouble.is_none());
        for (f, raw) in &old {
            fs::write(h(f), raw).unwrap();
        }
        assert!(there().trouble.is_some());
        drop(j.start("later").unwrap());
        assert!(there().trouble.is_some_and(|t| t.at.is_some()));
        v.write_index(&Index::default()).unwrap();
        assert!(there().trouble.is_some());

        // The account list says that there was one, and has to be there itself.
        fs::remove_file(dir.path().join("index")).unwrap();
        assert!(matches!(v.accounts(), Err(Error::Damaged(_))));
        assert!(matches!(v.existing_journal(), Err(Error::Damaged(_))));
    }

    #[test]
    fn an_account_has_one_user_at_a_time() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        v.add("a", "https://example.com/", sites()).unwrap();
        assert!(matches!(
            v.add("A", "https://example.com/", sites()),
            Err(Error::Exists(_))
        ));
        let other = Vault::open(dir.path(), &keys, None).unwrap();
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
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        Vault::open(dir.path(), &keys, None).unwrap();
        std::thread::scope(|s| {
            for i in 0..8 {
                let (dir, keys) = (dir.path(), &keys);
                s.spawn(move || {
                    let v = Vault::open(dir, keys, None).unwrap();
                    v.add(&format!("a{i}"), "https://example.com/", sites())
                        .unwrap();
                });
            }
        });
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        assert_eq!(v.accounts().unwrap().len(), 8);
    }
}
