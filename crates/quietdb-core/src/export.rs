//! Streaming export of a query or a whole table to a file.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::driver::{CancelFlag, DbSession};
use crate::error::Result;
use crate::format::{FormatOptions, FormatWriter, RowSink};
use crate::model::{ColumnMeta, Value};

/// Counts rows as they pass to the inner sink so a UI can show progress.
struct Counting<'a> {
    inner: &'a mut dyn RowSink,
    progress: Arc<AtomicU64>,
}

impl RowSink for Counting<'_> {
    fn columns(&mut self, columns: &[ColumnMeta]) -> Result<()> {
        self.inner.columns(columns)
    }
    fn row(&mut self, row: &[Value]) -> Result<()> {
        self.inner.row(row)?;
        self.progress.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        self.inner.finish()
    }
}

/// Runs `sql` and streams every row into `path` in the requested format.
/// Writes to a temporary file first; a failed or cancelled export leaves no
/// partial file behind.
pub async fn export_to_file(
    session: &dyn DbSession,
    sql: &str,
    path: &Path,
    opts: FormatOptions,
    cancel: &CancelFlag,
    progress: Arc<AtomicU64>,
) -> Result<u64> {
    let tmp = path.with_file_name(format!(
        ".{}.quietdb-partial",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "export".into())
    ));
    let file = File::create(&tmp)?;
    let mut writer = FormatWriter::new(BufWriter::with_capacity(256 * 1024, file), opts);
    let result = {
        let mut sink = Counting {
            inner: &mut writer,
            progress,
        };
        session.stream(sql, &mut sink, cancel).await
    };
    match result {
        Ok(n) => {
            drop(writer);
            std::fs::rename(&tmp, path)?;
            Ok(n)
        }
        Err(e) => {
            drop(writer);
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}
