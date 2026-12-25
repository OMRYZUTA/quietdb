//! Query history: an append-only JSON Lines file, newest last, capped.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::diag::Problem;
use crate::error::Result;
use crate::jsonl::JsonLines;

const KEEP: usize = 5000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    /// Unix time in milliseconds.
    pub at: u64,
    pub connection_id: String,
    pub connection_name: String,
    #[serde(default)]
    pub database: String,
    pub sql: String,
    pub elapsed_ms: u64,
    pub ok: bool,
    #[serde(default)]
    pub rows: Option<u64>,
    /// Why it failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
}

pub struct History {
    file: JsonLines<HistoryEntry>,
}

impl History {
    pub fn new(dir: &Path) -> Self {
        History {
            file: JsonLines::new(dir.join("history.jsonl"), KEEP),
        }
    }

    pub fn append(&self, entry: &HistoryEntry) -> Result<()> {
        self.file.append(entry)
    }

    /// Newest first, optionally filtered by connection and a case-insensitive
    /// substring of the SQL.
    pub fn list(&self, connection_id: Option<&str>, query: Option<&str>, limit: usize) -> Result<Vec<HistoryEntry>> {
        let q = query.map(|q| q.to_lowercase()).filter(|q| !q.is_empty());
        Ok(self
            .file
            .read_all()?
            .into_iter()
            .rev()
            .filter(|e| connection_id.is_none_or(|c| e.connection_id == c))
            .filter(|e| q.as_ref().is_none_or(|q| e.sql.to_lowercase().contains(q)))
            .take(limit)
            .collect())
    }

    pub fn clear(&self) -> Result<()> {
        self.file.clear()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_lists_filters_and_clears() {
        let dir = std::env::temp_dir().join(format!("quietdb-history-{}", uuid::Uuid::new_v4()));
        let h = History::new(&dir);
        for (i, sql) in ["select 1", "SELECT * FROM users", "update t set a = 1"]
            .iter()
            .enumerate()
        {
            h.append(&HistoryEntry {
                at: i as u64,
                connection_id: if i == 2 { "b".into() } else { "a".into() },
                connection_name: "x".into(),
                database: String::new(),
                sql: sql.to_string(),
                elapsed_ms: 1,
                ok: true,
                rows: None,
                problem: None,
            })
            .unwrap();
        }
        let all = h.list(None, None, 10).unwrap();
        assert_eq!(all.iter().map(|e| e.at).collect::<Vec<_>>(), vec![2, 1, 0]);
        assert_eq!(h.list(Some("a"), Some("users"), 10).unwrap().len(), 1);
        assert_eq!(h.list(None, None, 1).unwrap().len(), 1);
        h.clear().unwrap();
        assert!(h.list(None, None, 10).unwrap().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
