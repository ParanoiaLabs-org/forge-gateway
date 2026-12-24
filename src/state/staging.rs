//! Staged bundle files for MCP callers, who move bytes in chunks.
//! Entries are owned by one agent, capped in size and removed after a TTL.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::util::now;

use super::secret::new_id;

#[derive(Debug, Clone)]
struct Entry {
    agent: String,
    size: u64,
    created: u64,
    /// Uploads accept appends; finished downloads do not.
    writable: bool,
}

pub struct Staging {
    dir: PathBuf,
    ttl: u64,
    max_bytes: u64,
    entries: Mutex<HashMap<String, Entry>>,
}

impl Staging {
    /// Opens (and empties) `state_dir/staging`. Staged files never outlive a restart.
    pub fn open(state_dir: &Path, ttl: u64, max_bytes: u64) -> Result<Self, String> {
        let dir = state_dir.join("staging");
        std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        if let Ok(read) = std::fs::read_dir(&dir) {
            for entry in read.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(Self { dir, ttl, max_bytes, entries: Mutex::new(HashMap::new()) })
    }

    fn file(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    fn owned(&self, agent: &str, id: &str) -> Result<Entry, String> {
        let entries = self.entries.lock().unwrap();
        match entries.get(id) {
            Some(e) if e.agent == agent && e.created + self.ttl > now() => Ok(e.clone()),
            _ => Err(format!("no staged file '{id}' (unknown, expired or not yours)")),
        }
    }

    /// Start an empty staged file and return its id.
    pub async fn create(&self, agent: &str, prefix: &str) -> Result<String, String> {
        self.sweep().await;
        let id = new_id(prefix);
        tokio::fs::File::create(self.file(&id)).await.map_err(|e| e.to_string())?;
        self.entries.lock().unwrap().insert(
            id.clone(),
            Entry { agent: agent.to_string(), size: 0, created: now(), writable: true },
        );
        Ok(id)
    }

    /// Append bytes. With `offset` set, it must equal the current size, so a
    /// retried chunk is refused instead of duplicated.
    pub async fn append(&self, agent: &str, id: &str, offset: Option<u64>, data: &[u8]) -> Result<u64, String> {
        let entry = self.owned(agent, id)?;
        if !entry.writable {
            return Err("this staged file is read-only".into());
        }
        if let Some(offset) = offset {
            if offset != entry.size {
                return Err(format!("offset {offset} does not match the {} bytes received so far", entry.size));
            }
        }
        let new_size = entry.size + data.len() as u64;
        if new_size > self.max_bytes {
            return Err(format!("staged file would exceed the {} byte limit", self.max_bytes));
        }
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(self.file(id))
            .await
            .map_err(|e| e.to_string())?;
        file.write_all(data).await.map_err(|e| e.to_string())?;
        file.flush().await.map_err(|e| e.to_string())?;
        if let Some(e) = self.entries.lock().unwrap().get_mut(id) {
            e.size = new_size;
        }
        Ok(new_size)
    }

    /// Mark a file complete: no more appends.
    pub fn seal(&self, id: &str) {
        if let Some(e) = self.entries.lock().unwrap().get_mut(id) {
            e.writable = false;
        }
    }

    /// Path and size of a staged file the agent owns.
    pub fn locate(&self, agent: &str, id: &str) -> Result<(PathBuf, u64), String> {
        let entry = self.owned(agent, id)?;
        Ok((self.file(id), entry.size))
    }

    /// Read up to `max` bytes at `offset`. Returns the bytes and the total size.
    pub async fn read(&self, agent: &str, id: &str, offset: u64, max: u64) -> Result<(Vec<u8>, u64), String> {
        let entry = self.owned(agent, id)?;
        if offset > entry.size {
            return Err(format!("offset {offset} is past the end ({} bytes)", entry.size));
        }
        let want = max.min(entry.size - offset) as usize;
        let mut file = tokio::fs::File::open(self.file(id)).await.map_err(|e| e.to_string())?;
        file.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; want];
        file.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
        Ok((buf, entry.size))
    }

    pub async fn remove(&self, agent: &str, id: &str) -> Result<(), String> {
        self.owned(agent, id)?;
        self.entries.lock().unwrap().remove(id);
        let _ = tokio::fs::remove_file(self.file(id)).await;
        Ok(())
    }

    /// Drop expired entries and their files.
    pub async fn sweep(&self) {
        let at = now();
        let expired: Vec<String> = {
            let mut entries = self.entries.lock().unwrap();
            let ids: Vec<String> = entries
                .iter()
                .filter(|(_, e)| e.created + self.ttl <= at)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &ids {
                entries.remove(id);
            }
            ids
        };
        for id in expired {
            let _ = tokio::fs::remove_file(self.file(&id)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staging(ttl: u64, max: u64) -> Staging {
        let dir = std::env::temp_dir().join(format!("fgw-stage-{}", crate::util::hex(&crate::util::random_bytes::<6>())));
        Staging::open(&dir, ttl, max).unwrap()
    }

    #[tokio::test]
    async fn append_read_and_ownership() {
        let s = staging(60, 100);
        let id = s.create("claude", "up_").await.unwrap();
        assert_eq!(s.append("claude", &id, Some(0), b"hello ").await.unwrap(), 6);
        assert_eq!(s.append("claude", &id, None, b"world").await.unwrap(), 11);
        assert!(s.append("claude", &id, Some(6), b"again").await.is_err(), "stale offset");
        assert!(s.append("eve", &id, None, b"x").await.is_err(), "not the owner");
        let (bytes, total) = s.read("claude", &id, 6, 100).await.unwrap();
        assert_eq!((bytes.as_slice(), total), (b"world".as_slice(), 11));
        assert!(s.read("eve", &id, 0, 10).await.is_err());
        s.seal(&id);
        assert!(s.append("claude", &id, None, b"x").await.is_err());
    }

    #[tokio::test]
    async fn size_cap_and_expiry() {
        let s = staging(60, 4);
        let id = s.create("claude", "up_").await.unwrap();
        assert!(s.append("claude", &id, None, b"12345").await.is_err());
        let s = staging(0, 100);
        let id = s.create("claude", "up_").await.unwrap();
        assert!(s.append("claude", &id, None, b"x").await.is_err(), "ttl 0 expires at once");
    }
}
