//! An append-only JSON Lines file, oldest first, trimmed to its newest
//! entries now and then. Query history and the diagnostic log use it.

use std::io::{BufRead, Write};
use std::marker::PhantomData;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::Result;
use crate::store::write_atomic;

/// Appends between trims: trimming rewrites the file, so not on every append.
const TRIM_EVERY: usize = 500;

pub(crate) struct JsonLines<T> {
    path: PathBuf,
    keep: usize,
    /// Appends since start; also serialises access to the file.
    lock: Mutex<usize>,
    _entry: PhantomData<fn() -> T>,
}

impl<T: Serialize + DeserializeOwned> JsonLines<T> {
    pub fn new(path: PathBuf, keep: usize) -> Self {
        JsonLines {
            path,
            keep,
            lock: Mutex::new(0),
            _entry: PhantomData,
        }
    }

    pub fn append(&self, entry: &T) -> Result<()> {
        let mut appended = self.lock.lock().unwrap();
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        f.write_all(&line)?;
        *appended += 1;
        if (*appended).is_multiple_of(TRIM_EVERY) {
            let all = self.read_unlocked()?;
            if all.len() > self.keep {
                let mut out = Vec::new();
                for e in &all[all.len() - self.keep..] {
                    out.extend(serde_json::to_vec(e)?);
                    out.push(b'\n');
                }
                write_atomic(&self.path, &out)?;
            }
        }
        Ok(())
    }

    /// Every entry, oldest first. Lines that do not parse are skipped.
    pub fn read_all(&self) -> Result<Vec<T>> {
        let _g = self.lock.lock().unwrap();
        self.read_unlocked()
    }

    fn read_unlocked(&self) -> Result<Vec<T>> {
        let f = match std::fs::File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        Ok(std::io::BufReader::new(f)
            .lines()
            .map_while(|l| l.ok())
            .filter_map(|l| serde_json::from_str(&l).ok())
            .collect())
    }

    pub fn clear(&self) -> Result<()> {
        let _g = self.lock.lock().unwrap();
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}
