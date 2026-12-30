//! The conversations of tasks that were given in the app. What is in them is the
//! business of whoever writes them.
//!
//! Each has two files: a short head for lists, and the body with everything.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use zeroize::Zeroizing;

use crate::providers::clean;
use crate::{Result, Vault, create_private_dir, remove_if_there};

impl Vault {
    /// Writes a conversation. The head goes last, so one that is listed has a body.
    pub fn set_talk(&self, id: &str, head: &[u8], body: &[u8]) -> Result<()> {
        create_private_dir(&self.talks_dir())?;
        let id = clean(id);
        self.write_sealed(&self.talk_path(&id), &format!("talks/{id}"), body)?;
        self.write_sealed(&self.head_path(&id), &format!("talks/{id}/head"), head)
    }

    pub fn talk(&self, id: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let id = clean(id);
        self.read_sealed(&self.talk_path(&id), &format!("talks/{id}"))
    }

    /// The heads of all conversations, by their ids. One that cannot be read is left out,
    /// so that it does not take the others with it.
    pub fn talks(&self) -> Result<Vec<(String, Zeroizing<Vec<u8>>)>> {
        let mut all = Vec::new();
        for id in self.talk_ids()? {
            let head = self.read_sealed(&self.head_path(&id), &format!("talks/{id}/head"));
            if let Ok(Some(h)) = head {
                all.push((id, h));
            }
        }
        Ok(all)
    }

    pub fn remove_talk(&self, id: &str) -> Result<()> {
        let id = clean(id);
        remove_if_there(&self.head_path(&id))?;
        Ok(remove_if_there(&self.talk_path(&id))?)
    }

    /// Deletes the conversations that nobody has written to for `age`, or all of them.
    pub fn remove_talks(&self, age: Option<Duration>) -> Result<()> {
        let limit = age.and_then(|a| SystemTime::now().checked_sub(a));
        if age.is_some() && limit.is_none() {
            return Ok(());
        }
        for id in self.talk_ids()? {
            let changed = fs::metadata(self.talk_path(&id)).and_then(|m| m.modified());
            if limit.is_none_or(|l| changed.is_ok_and(|c| c < l)) {
                self.remove_talk(&id)?;
            }
        }
        Ok(())
    }

    fn talk_ids(&self) -> Result<Vec<String>> {
        let files = match fs::read_dir(self.talks_dir()) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut ids: Vec<String> = files
            .flatten()
            .filter_map(|f| {
                let name = f.file_name().into_string().ok()?;
                let id = name.strip_suffix(".head").unwrap_or(&name);
                // Not what a write in progress is called.
                (!id.is_empty() && clean(id) == id).then(|| id.to_string())
            })
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    fn talks_dir(&self) -> PathBuf {
        self.dir.join("talks")
    }

    fn talk_path(&self, id: &str) -> PathBuf {
        self.talks_dir().join(id)
    }

    fn head_path(&self, id: &str) -> PathBuf {
        self.talks_dir().join(format!("{id}.head"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::memory_keys;

    #[test]
    fn conversations_are_sealed_listed_and_deleted_by_age() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        assert!(v.talks().unwrap().is_empty());
        v.set_talk("a1", b"head one", b"body one").unwrap();
        v.set_talk("b2", b"head two", b"body two").unwrap();
        let raw = fs::read(dir.path().join("talks/a1")).unwrap();
        assert!(!raw.windows(4).any(|w| w == b"body"));
        assert_eq!(&**v.talk("a1").unwrap().unwrap(), b"body one");
        let heads = v.talks().unwrap();
        let heads: Vec<_> = heads.iter().map(|(id, h)| (&**id, &***h)).collect();
        assert_eq!(heads, [("a1", &b"head one"[..]), ("b2", b"head two")]);
        // One cannot stand in for the other.
        fs::copy(dir.path().join("talks/a1"), dir.path().join("talks/b2")).unwrap();
        assert!(v.talk("b2").is_err());

        let old = SystemTime::now() - Duration::from_secs(3 * 86_400);
        fs::File::options()
            .write(true)
            .open(dir.path().join("talks/a1"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        v.remove_talks(Some(Duration::from_secs(2 * 86_400)))
            .unwrap();
        assert!(v.talk("a1").unwrap().is_none());
        assert_eq!(v.talks().unwrap().len(), 1);
        v.remove_talks(None).unwrap();
        assert_eq!(fs::read_dir(dir.path().join("talks")).unwrap().count(), 0);
    }

    #[test]
    fn an_id_cannot_leave_the_folder() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), memory_keys());
        let v = Vault::open(dir.path(), &keys, None).unwrap();
        v.set_talk("../index", b"h", b"b").unwrap();
        assert!(v.accounts().is_ok());
        assert!(dir.path().join("talks/index").exists());
    }
}
