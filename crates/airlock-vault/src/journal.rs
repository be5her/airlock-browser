//! An encrypted log that shows when somebody has changed it.
//!
//! One book per session, and an index of all books. Every record is sealed together
//! with its place and the hash of the record before it, so that none can be changed,
//! moved, left out or put into another book. When a book is closed, the index notes how
//! many records it has and the hash of the last one. How far the index itself goes is
//! kept in `head`, along with what was once found to be wrong with it, so that writing
//! on does not cover it up.
//!
//! What this cannot show: that the whole vault was put back to an older state, or
//! deleted. A book whose process died has no end in the index, so records missing at
//! its end go unnoticed; it is reported as cut short. And whoever can use the vault's
//! key can write whatever they like.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chacha20poly1305::XChaCha20Poly1305;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    Error, Key, Result, cipher, create_private_dir, from_hex, lock_index, now, random_id,
    remove_if_there, seal, to_hex, unseal, write_atomic,
};

type Hash = [u8; 32];
/// Far more than one record ever needs. A length beyond it is damage.
const MAX_RECORD: usize = 64 << 20;

pub struct Journal {
    dir: PathBuf,
    id: String,
    cipher: XChaCha20Poly1305,
}

#[derive(Default, Serialize, Deserialize)]
struct Head {
    count: u64,
    last: String,
    /// Length of the index file.
    len: u64,
    /// What was wrong with the index when it was written on, and when that was.
    trouble: Option<Trouble>,
}

/// Damage to the list of books.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trouble {
    /// When it was noticed, unless that is now.
    pub at: Option<u64>,
    pub what: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum Line {
    Started {
        book: String,
        at: u64,
        about: String,
    },
    Ended {
        book: String,
        count: u64,
        last: String,
    },
    Dropped {
        books: Vec<String>,
        at: u64,
        by_age: bool,
    },
}

/// Whether a book is as it was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "why", rename_all = "kebab-case")]
pub enum Health {
    Whole,
    /// Still being written.
    Open,
    /// The process ended without closing it. Its last records may be missing.
    CutShort,
    Altered(String),
}

#[derive(Debug, Clone)]
pub struct BookInfo {
    pub name: String,
    pub at: u64,
    /// What it was started with.
    pub about: String,
    pub open: bool,
}

#[derive(Debug, Default)]
pub struct Shelf {
    /// Latest first.
    pub books: Vec<BookInfo>,
    pub trouble: Option<Trouble>,
    /// When books were last deleted other than by age, and how many.
    pub cleared: Option<(u64, usize)>,
}

pub struct Reading {
    /// `None` where a record cannot be trusted.
    pub records: Vec<Option<Zeroizing<Vec<u8>>>>,
    pub health: Health,
}

struct Chain {
    name: String,
    count: u64,
    last: Hash,
}

impl Chain {
    fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            count: 0,
            last: [0; 32],
        }
    }

    fn aad(&self, journal: &str, before: &Hash) -> Vec<u8> {
        let (name, n) = (&self.name, self.count);
        format!("airlock-journal/1/{journal}/{name}/{n}/{}", to_hex(before)).into_bytes()
    }
}

struct Scan {
    records: Vec<Option<Zeroizing<Vec<u8>>>>,
    chain: Chain,
    /// Hash of every record.
    hashes: Vec<Hash>,
    /// What is wrong, if anything.
    altered: Option<String>,
    /// The last record is incomplete, as after a crash.
    torn: bool,
    len: u64,
}

impl Journal {
    /// Opens the journal in `dir`. `key` must not be used for anything else.
    pub(crate) fn open(dir: PathBuf, id: String, key: &Key) -> Arc<Self> {
        Arc::new(Self {
            cipher: cipher(key),
            dir,
            id,
        })
    }

    /// Begins an empty journal. From then on it is an error if nothing is there.
    pub(crate) fn create(&self) -> Result<()> {
        create_private_dir(&self.dir)?;
        self.write_head(&Head::default())
    }

    fn book_path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.book"))
    }

    fn append(&self, file: &mut File, chain: &mut Chain, data: &[u8]) -> Result<u64> {
        let sealed = seal(&self.cipher, &chain.aad(&self.id, &chain.last), data);
        let len = u32::try_from(sealed.len()).map_err(|_| io::Error::other("record too large"))?;
        // In one write, so that a crash cannot leave half of it in front of another.
        let raw = [&len.to_le_bytes()[..], &chain.last, &sealed].concat();
        file.write_all(&raw)?;
        chain.last = Sha256::digest(&sealed).into();
        chain.count += 1;
        Ok(raw.len() as u64)
    }

    fn scan(&self, path: &Path, name: &str) -> Result<Scan> {
        let raw = match fs::read(path) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let mut s = Scan {
            records: Vec::new(),
            chain: Chain::new(name),
            hashes: Vec::new(),
            altered: None,
            torn: false,
            len: raw.len() as u64,
        };
        let mut rest = &raw[..];
        while !rest.is_empty() {
            let part = rest.split_first_chunk::<4>().and_then(|(len, r)| {
                let len = u32::from_le_bytes(*len) as usize;
                let (before, r) = r.split_first_chunk::<32>()?;
                let (sealed, r) = r.split_at_checked(len)?;
                Some((before, sealed, r))
            });
            let Some((before, sealed, r)) = part else {
                let len = rest.first_chunk::<4>().map(|l| u32::from_le_bytes(*l));
                if len.is_some_and(|l| l as usize > MAX_RECORD) {
                    let n = s.chain.count + 1;
                    s.altered
                        .get_or_insert(format!("nothing after record {n} can be read"));
                }
                s.torn = true;
                break;
            };
            let n = s.chain.count + 1;
            // Going by what the record says came before it, those after a changed one
            // can still be read.
            let data = unseal(&self.cipher, &s.chain.aad(&self.id, before), sealed);
            if data.is_none() {
                s.altered
                    .get_or_insert(format!("record {n} was changed or moved"));
            } else if *before != s.chain.last {
                s.altered
                    .get_or_insert(format!("something before record {n} was changed"));
            }
            s.records.push(data.map(Zeroizing::new));
            s.chain.last = Sha256::digest(sealed).into();
            s.hashes.push(s.chain.last);
            s.chain.count = n;
            rest = r;
        }
        Ok(s)
    }

    fn head_aad(&self) -> Vec<u8> {
        format!("airlock-journal/1/{}/head", self.id).into_bytes()
    }

    fn write_head(&self, head: &Head) -> Result<()> {
        let raw = serde_json::to_vec(head).expect("serialisable");
        let sealed = seal(&self.cipher, &self.head_aad(), &raw);
        write_atomic(&self.dir.join("head"), &sealed)
    }

    fn head(&self) -> Result<Option<Head>> {
        let raw = match fs::read(self.dir.join("head")) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let data = unseal(&self.cipher, &self.head_aad(), &raw);
        Ok(data.and_then(|d| serde_json::from_slice(&d).ok()))
    }

    /// Reads the index and says what is wrong with it. An index that goes further than
    /// its head is not: a crash in between leaves it like that.
    fn check_index(&self, head: Option<&Head>) -> Result<(Scan, Option<Trouble>)> {
        let s = self.scan(&self.dir.join("index"), "index")?;
        let what = match head {
            None => Some("its end marker was deleted or changed".to_string()),
            Some(h) => match &h.trouble {
                Some(t) => return Ok((s, Some(t.clone()))),
                None => {
                    let there = match h.count {
                        0 => true,
                        n => s
                            .hashes
                            .get(n as usize - 1)
                            .is_some_and(|x| to_hex(x) == h.last),
                    };
                    let missing = || (!there).then(|| "its end is missing".to_string());
                    s.altered.clone().or_else(missing)
                }
            },
        };
        Ok((s, what.map(|what| Trouble { at: None, what })))
    }

    fn note(&self, line: &Line) -> Result<()> {
        // Its folder may be gone. That shows in the head.
        create_private_dir(&self.dir)?;
        let _guard = lock_index(&self.dir)?;
        let path = self.dir.join("index");
        let len = fs::metadata(&path).map_or(0, |m| m.len());
        let head = self.head()?;
        // The head saves reading all of it, as long as it fits.
        let known = head.as_ref().filter(|h| h.len == len).and_then(|h| {
            let last = match h.count {
                0 => [0; 32],
                _ => from_hex(&h.last)?.try_into().ok()?,
            };
            let name = "index".into();
            Some(Chain {
                name,
                count: h.count,
                last,
            })
        });
        let mut trouble = head.as_ref().and_then(|h| h.trouble.clone());
        let (mut chain, mut len) = match known {
            Some(c) => (c, len),
            None => {
                let (s, found) = self.check_index(head.as_ref())?;
                trouble = found.map(|t| Trouble {
                    at: t.at.or(Some(now())),
                    ..t
                });
                let whole = if s.torn {
                    self.whole_len(&path)?
                } else {
                    s.len
                };
                if s.torn {
                    // Left by a crash. What follows would be unreadable.
                    OpenOptions::new().write(true).open(&path)?.set_len(whole)?;
                }
                (s.chain, whole)
            }
        };
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        let raw = serde_json::to_vec(line).expect("serialisable");
        len += self.append(&mut file, &mut chain, &raw)?;
        file.sync_data()?;
        self.write_head(&Head {
            count: chain.count,
            last: to_hex(&chain.last),
            len,
            trouble,
        })
    }

    /// Length of a file without an incomplete record at its end.
    fn whole_len(&self, path: &Path) -> Result<u64> {
        let raw = fs::read(path)?;
        let mut at = 0;
        while let Some(len) = raw.get(at..at + 4) {
            let next = at + 36 + u32::from_le_bytes(len.try_into().expect("four")) as usize;
            if next > raw.len() {
                break;
            }
            at = next;
        }
        Ok(at as u64)
    }

    /// Starts a book. `about` is what the list of books shows.
    pub fn start(self: &Arc<Self>, about: &str) -> Result<Book> {
        create_private_dir(&self.dir)?;
        let name = random_id();
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(format!("{name}.lock")))?;
        lock.lock()?;
        let file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(self.book_path(&name))?;
        self.note(&Line::Started {
            book: name.clone(),
            at: now(),
            about: about.into(),
        })?;
        Ok(Book {
            chain: Chain::new(&name),
            journal: self.clone(),
            file,
            lock: Some(lock),
        })
    }

    fn lines(&self) -> Result<(Vec<Line>, Option<Trouble>)> {
        // Not while a line is being added.
        create_private_dir(&self.dir)?;
        let _guard = lock_index(&self.dir)?;
        let (s, trouble) = self.check_index(self.head()?.as_ref())?;
        let lines = s.records.iter().flatten();
        let lines = lines.filter_map(|r| serde_json::from_slice(r).ok());
        Ok((lines.collect(), trouble))
    }

    /// What there is, and whether the list of it can be trusted.
    pub fn books(&self) -> Result<Shelf> {
        let (lines, trouble) = self.lines()?;
        let mut shelf = Shelf {
            trouble,
            ..Default::default()
        };
        let mut all: BTreeMap<String, BookInfo> = BTreeMap::new();
        for l in lines {
            match l {
                Line::Started { book, at, about } => {
                    let b = BookInfo {
                        name: book.clone(),
                        at,
                        about,
                        open: true,
                    };
                    all.insert(book, b);
                }
                Line::Ended { book, .. } => {
                    if let Some(b) = all.get_mut(&book) {
                        b.open = false;
                    }
                }
                Line::Dropped { books, at, by_age } => {
                    books.iter().for_each(|b| drop(all.remove(b)));
                    if !by_age {
                        shelf.cleared = Some((at, books.len()));
                    }
                }
            }
        }
        shelf.books = all.into_values().collect();
        for b in shelf.books.iter_mut().filter(|b| b.open) {
            b.open = self.in_use(&b.name);
        }
        shelf
            .books
            .sort_by(|a, b| (b.at, &b.name).cmp(&(a.at, &a.name)));
        Ok(shelf)
    }

    fn in_use(&self, name: &str) -> bool {
        let lock = OpenOptions::new()
            .write(true)
            .open(self.dir.join(format!("{name}.lock")));
        lock.is_ok_and(|l| l.try_lock().is_err())
    }

    /// Reads a book and checks it against the index.
    pub fn read(&self, name: &str) -> Result<Reading> {
        let (lines, _) = self.lines()?;
        let mut started = false;
        let mut end = None;
        for l in lines {
            match l {
                Line::Started { book, .. } if book == name => started = true,
                Line::Ended { book, count, last } if book == name => end = Some((count, last)),
                _ => {}
            }
        }
        if !started {
            return Err(Error::NotFound(name.into()));
        }
        let open = end.is_none() && self.in_use(name);
        let path = self.book_path(name);
        let s = self.scan(&path, name)?;
        let missing = end
            .as_ref()
            .is_some_and(|(count, last)| s.chain.count != *count || to_hex(&s.chain.last) != *last);
        let health = match s.altered {
            _ if !path.exists() => Health::Altered("its file was deleted".into()),
            Some(why) => Health::Altered(why),
            None if missing => Health::Altered("records at its end are missing".into()),
            None if end.is_some() => Health::Whole,
            None if open => Health::Open,
            None => Health::CutShort,
        };
        Ok(Reading {
            records: s.records,
            health,
        })
    }

    /// Deletes closed books: those older than `age`, or all of them.
    pub fn delete(&self, age: Option<Duration>) -> Result<()> {
        let limit = age.map(|a| now().saturating_sub(a.as_secs()));
        let old: HashSet<_> = self
            .books()?
            .books
            .into_iter()
            .filter(|b| !b.open && limit.is_none_or(|l| b.at < l))
            .map(|b| b.name)
            .collect();
        if old.is_empty() {
            return Ok(());
        }
        // Noted first: files that are gone without a note look like tampering.
        self.note(&Line::Dropped {
            books: old.iter().cloned().collect(),
            at: now(),
            by_age: age.is_some(),
        })?;
        // Also what an earlier attempt could not delete. But a list that was tampered
        // with is no reason to delete what it does not mention.
        let shelf = self.books()?;
        let sound = shelf.trouble.is_none();
        let kept: HashSet<_> = shelf.books.into_iter().map(|b| b.name).collect();
        for f in fs::read_dir(&self.dir)?.flatten() {
            let path = f.path();
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let ours = path.extension().is_some_and(|e| e == "book" || e == "lock");
            let gone = old.contains(&*name) || sound && !kept.contains(&*name);
            if ours && name != "index" && gone && !self.in_use(&name) {
                remove_if_there(&path)?;
            }
        }
        Ok(())
    }
}

/// A book being written. Dropping it closes it.
pub struct Book {
    journal: Arc<Journal>,
    chain: Chain,
    file: File,
    lock: Option<File>,
}

impl Book {
    pub fn add(&mut self, data: &[u8]) -> Result<()> {
        self.journal
            .append(&mut self.file, &mut self.chain, data)
            .map(drop)
    }
}

impl Drop for Book {
    fn drop(&mut self) {
        let _ = self.file.sync_data();
        let _ = self.journal.note(&Line::Ended {
            book: self.chain.name.clone(),
            count: self.chain.count,
            last: to_hex(&self.chain.last),
        });
        self.lock.take();
        let lock = self.journal.dir.join(format!("{}.lock", self.chain.name));
        let _ = remove_if_there(&lock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vault;
    use crate::tests::MemoryKeys;

    fn texts(r: &Reading) -> Vec<Option<String>> {
        let text = |r: &Option<Zeroizing<Vec<u8>>>| {
            r.as_ref().map(|r| String::from_utf8(r.to_vec()).unwrap())
        };
        r.records.iter().map(text).collect()
    }

    #[test]
    fn changes_to_a_journal_show() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let vault = || Vault::open(dir.path(), &keys, None).unwrap();
        let open = || vault().journal().unwrap();
        let j = open();
        let dir = dir.path().join("history");
        let mut a = j.start("first").unwrap();
        let mut b = j.start("second").unwrap();
        for i in 0..4 {
            a.add(format!("secret a{i}").as_bytes()).unwrap();
            b.add(format!("secret b{i}").as_bytes()).unwrap();
        }
        let shelf = || {
            let s = open().books().unwrap();
            (s.books, s.trouble)
        };
        let (books, trouble) = shelf();
        assert!(trouble.is_none() && books.iter().all(|b| b.open));
        let name = |about: &str| {
            let b = books.iter().find(|b| b.about == about);
            b.unwrap().name.clone()
        };
        let (na, nb) = (name("first"), name("second"));
        assert_eq!(j.read(&na).unwrap().health, Health::Open);
        drop((a, b));
        let whole = j.read(&na).unwrap();
        assert_eq!(whole.health, Health::Whole);
        assert_eq!(texts(&whole)[3].as_deref(), Some("secret a3"));
        for f in fs::read_dir(&dir).unwrap().flatten() {
            let raw = fs::read(f.path()).unwrap();
            let shown = [&b"secret"[..], b"first"].map(|s| raw.windows(s.len()).any(|w| w == s));
            assert_eq!(shown, [false, false], "{:?}", f.path());
        }

        let path = j.book_path(&na);
        let good = fs::read(&path).unwrap();
        let size = good.len() / 4;
        let altered = |raw: &[u8]| {
            fs::write(&path, raw).unwrap();
            let r = j.read(&na).unwrap();
            assert!(matches!(r.health, Health::Altered(_)), "{:?}", r.health);
            texts(&r)
        };
        // One byte changed: that record is lost, the others can still be read.
        let mut raw = good.clone();
        raw[size + 60] ^= 1;
        let t = altered(&raw);
        assert!(
            t[1].is_none() && t[3].as_deref() == Some("secret a3"),
            "{t:?}"
        );
        // Left out, cut off, swapped, taken from another book, gone.
        altered(&[&good[..size], &good[2 * size..]].concat());
        altered(&good[..3 * size]);
        altered(&good[..3 * size + 10]);
        altered(&[&good[size..2 * size], &good[..size], &good[2 * size..]].concat());
        altered(&fs::read(j.book_path(&nb)).unwrap());
        altered(&[]);
        fs::remove_file(&path).unwrap();
        assert!(matches!(j.read(&na).unwrap().health, Health::Altered(_)));
        fs::write(&path, &good).unwrap();
        assert_eq!(j.read(&na).unwrap().health, Health::Whole);

        // The same goes for the list of books.
        let index = dir.join("index");
        let good = fs::read(&index).unwrap();
        let cut = open().whole_len(&index).unwrap() as usize;
        assert_eq!(cut, good.len());
        let first = 36 + u32::from_le_bytes(good[..4].try_into().unwrap()) as usize;
        for raw in [&good[..first], &good[first..], &[]] {
            fs::write(&index, raw).unwrap();
            assert!(shelf().1.is_some());
        }
        fs::write(&index, &good).unwrap();
        assert!(shelf().1.is_none());

        // A process that dies leaves a book without an end, and maybe half a line.
        let mut c = j.start("third").unwrap();
        c.add(b"x").unwrap();
        let nc = c.chain.name.clone();
        c.lock.take();
        std::mem::forget(c);
        let mut f = OpenOptions::new().append(true).open(&index).unwrap();
        f.write_all(&[200, 0, 0, 0, 1]).unwrap();
        assert_eq!(open().read(&nc).unwrap().health, Health::CutShort);
        drop(open().start("fourth").unwrap());
        let (books, trouble) = shelf();
        assert!(trouble.is_none() && books.len() == 4, "{trouble:?}");

        // Old ones go, and that is no damage.
        std::thread::sleep(Duration::from_millis(2100));
        let _open = j.start("fifth").unwrap();
        j.delete(Some(Duration::from_secs(1))).unwrap();
        let (books, trouble) = shelf();
        assert!(trouble.is_none() && books.len() == 1 && books[0].about == "fifth");
        assert!(!path.exists() && j.books().unwrap().cleared.is_none());
        drop(j.start("sixth").unwrap());
        j.delete(None).unwrap();
        assert_eq!(j.books().unwrap().cleared.unwrap().1, 1);

        // Writing on does not cover up what was done to the list.
        let good = fs::read(&index).unwrap();
        fs::write(&index, &good[..first]).unwrap();
        drop(j.start("seventh").unwrap());
        drop(j.start("eighth").unwrap());
        assert!(shelf().1.is_some_and(|t| t.at.is_some()));
        // Nor does deleting all of it.
        fs::remove_dir_all(&dir).unwrap();
        assert!(shelf().1.is_some());
        drop(open().start("ninth").unwrap());
        assert!(shelf().1.is_some());
    }
}
