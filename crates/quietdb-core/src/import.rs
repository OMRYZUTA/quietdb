//! CSV import into an existing table: preview with column mapping, then batch
//! inserts inside one transaction.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::dialect::Dialect;
use crate::driver::{CancelFlag, DbSession};
use crate::error::{Error, Result};
use crate::model::TableRef;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvOptions {
    #[serde(default = "default_delimiter")]
    pub delimiter: char,
    #[serde(default = "default_true")]
    pub has_header: bool,
}

fn default_delimiter() -> char {
    ','
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvPreview {
    /// Header names, or `column_1..n` when the file has no header.
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OnError {
    /// Roll back everything on the first bad row.
    #[default]
    Abort,
    /// Skip bad rows, load the rest, report the skipped ones.
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOptions {
    #[serde(flatten)]
    pub csv: CsvOptions,
    /// For each CSV column, the table column it loads into, or None to skip.
    pub mapping: Vec<Option<String>>,
    #[serde(default = "default_true")]
    pub empty_as_null: bool,
    #[serde(default)]
    pub on_error: OnError,
    #[serde(default = "default_batch")]
    pub batch_size: usize,
}

fn default_batch() -> usize {
    500
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RowError {
    /// 1-based line number in the file (header included).
    pub line: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub rows_read: u64,
    pub rows_loaded: u64,
    pub committed: bool,
    pub errors: Vec<RowError>,
    /// Errors beyond the ones listed.
    pub more_errors: u64,
}

const MAX_REPORTED_ERRORS: usize = 100;

fn reader(path: &Path, opts: &CsvOptions) -> Result<csv::Reader<std::fs::File>> {
    if !opts.delimiter.is_ascii() {
        return Err(Error::invalid("Delimiter must be a single ASCII character"));
    }
    Ok(csv::ReaderBuilder::new()
        .delimiter(opts.delimiter as u8)
        .has_headers(false)
        .flexible(true)
        .from_path(path)?)
}

pub fn preview(path: &Path, opts: &CsvOptions, limit: usize) -> Result<CsvPreview> {
    let mut rdr = reader(path, opts)?;
    let mut records = rdr.records();
    let mut headers = Vec::new();
    if opts.has_header
        && let Some(h) = records.next()
    {
        headers = h?
            .iter()
            .map(|s| s.trim_start_matches('\u{feff}').to_string())
            .collect();
    }
    let mut rows = Vec::new();
    for rec in records.take(limit) {
        rows.push(rec?.iter().map(str::to_string).collect::<Vec<_>>());
    }
    let width = rows.iter().map(Vec::len).chain([headers.len()]).max().unwrap_or(0);
    if headers.len() < width {
        for i in headers.len()..width {
            headers.push(format!("column_{}", i + 1));
        }
    }
    Ok(CsvPreview { headers, rows })
}

struct PendingRow {
    line: u64,
    values: Vec<Option<String>>,
}

fn insert_sql(dialect: Dialect, table: &str, columns: &str, rows: &[PendingRow]) -> String {
    let mut sql = format!("INSERT INTO {table} ({columns}) VALUES ");
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            sql.push_str(", ");
        }
        sql.push('(');
        for (j, v) in r.values.iter().enumerate() {
            if j > 0 {
                sql.push_str(", ");
            }
            sql.push_str(&dialect.literal_or_null(v.as_deref()));
        }
        sql.push(')');
    }
    sql
}

/// Loads a CSV file into `target`. `session` must be dedicated to this import.
pub async fn import_csv(
    session: &dyn DbSession,
    target: &TableRef,
    path: &Path,
    opts: &ImportOptions,
    cancel: &CancelFlag,
    progress: Arc<AtomicU64>,
) -> Result<ImportReport> {
    let dialect = session.dialect();
    let mapped: Vec<(usize, &str)> = opts
        .mapping
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.as_deref().filter(|c| !c.is_empty()).map(|c| (i, c)))
        .collect();
    if mapped.is_empty() {
        return Err(Error::invalid("Map at least one CSV column to a table column"));
    }
    let mut seen = std::collections::HashSet::new();
    for (_, c) in &mapped {
        if !seen.insert(*c) {
            return Err(Error::invalid(format!("Column {c} is mapped more than once")));
        }
    }
    let table = dialect.qualify(&target.schema, &target.table);
    let columns = mapped
        .iter()
        .map(|(_, c)| dialect.quote_ident(c))
        .collect::<Vec<_>>()
        .join(", ");
    let batch_size = opts.batch_size.clamp(1, 10_000);

    let mut rdr = reader(path, &opts.csv)?;
    let mut report = ImportReport {
        rows_read: 0,
        rows_loaded: 0,
        committed: false,
        errors: Vec::new(),
        more_errors: 0,
    };
    let mut batch: Vec<PendingRow> = Vec::with_capacity(batch_size);
    let mut line = 0u64;

    session.execute("BEGIN").await?;
    let outcome: Result<bool> = async {
        let mut records = rdr.records();
        if opts.csv.has_header {
            records.next().transpose()?;
            line += 1;
        }
        loop {
            cancel.check()?;
            let rec = records.next();
            let done = rec.is_none();
            if let Some(rec) = rec {
                line += 1;
                report.rows_read += 1;
                match rec {
                    Ok(rec) => {
                        let values = mapped
                            .iter()
                            .map(|(i, _)| match rec.get(*i) {
                                Some("") if opts.empty_as_null => None,
                                Some(v) => Some(v.to_string()),
                                None => None,
                            })
                            .collect();
                        if rec.len() < opts.mapping.len() && mapped.iter().any(|(i, _)| *i >= rec.len()) {
                            record_error(
                                &mut report,
                                line,
                                format!("expected {} fields, found {}", opts.mapping.len(), rec.len()),
                            );
                            if opts.on_error == OnError::Abort {
                                return Ok(false);
                            }
                        } else {
                            batch.push(PendingRow { line, values });
                        }
                    }
                    Err(e) => {
                        record_error(&mut report, line, e.to_string());
                        if opts.on_error == OnError::Abort {
                            return Ok(false);
                        }
                    }
                }
            }
            if (batch.len() >= batch_size || (done && !batch.is_empty()))
                && !flush(
                    session,
                    dialect,
                    &table,
                    &columns,
                    &mut batch,
                    opts.on_error,
                    &mut report,
                    &progress,
                )
                .await?
            {
                return Ok(false);
            }
            if done {
                return Ok(true);
            }
        }
    }
    .await;

    match outcome {
        Ok(true) => {
            if let Err(e) = session.execute("COMMIT").await {
                let _ = session.execute("ROLLBACK").await;
                return Err(e);
            }
            report.committed = true;
            Ok(report)
        }
        Ok(false) => {
            session.execute("ROLLBACK").await?;
            report.rows_loaded = 0;
            Ok(report)
        }
        Err(e) => {
            let _ = session.execute("ROLLBACK").await;
            Err(e)
        }
    }
}

fn record_error(report: &mut ImportReport, line: u64, message: String) {
    if report.errors.len() < MAX_REPORTED_ERRORS {
        report.errors.push(RowError { line, message });
    } else {
        report.more_errors += 1;
    }
}

/// Inserts a batch under a savepoint. When the batch fails, retries row by row
/// to pinpoint the bad rows. Returns false when the import must abort.
#[allow(clippy::too_many_arguments)]
async fn flush(
    session: &dyn DbSession,
    dialect: Dialect,
    table: &str,
    columns: &str,
    batch: &mut Vec<PendingRow>,
    on_error: OnError,
    report: &mut ImportReport,
    progress: &AtomicU64,
) -> Result<bool> {
    session.execute("SAVEPOINT quietdb_batch").await?;
    match session.execute(&insert_sql(dialect, table, columns, batch)).await {
        Ok(_) => {
            session.execute("RELEASE SAVEPOINT quietdb_batch").await?;
            report.rows_loaded += batch.len() as u64;
            progress.fetch_add(batch.len() as u64, Ordering::Relaxed);
            batch.clear();
            return Ok(true);
        }
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(_) => {
            session.execute("ROLLBACK TO SAVEPOINT quietdb_batch").await?;
        }
    }
    for row in batch.drain(..) {
        session.execute("SAVEPOINT quietdb_row").await?;
        match session
            .execute(&insert_sql(dialect, table, columns, std::slice::from_ref(&row)))
            .await
        {
            Ok(_) => {
                session.execute("RELEASE SAVEPOINT quietdb_row").await?;
                report.rows_loaded += 1;
                progress.fetch_add(1, Ordering::Relaxed);
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                session.execute("ROLLBACK TO SAVEPOINT quietdb_row").await?;
                record_error(report, row.line, e.to_string());
                if on_error == OnError::Abort {
                    return Ok(false);
                }
            }
        }
    }
    session.execute("RELEASE SAVEPOINT quietdb_batch").await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_with_and_without_header() {
        let dir = std::env::temp_dir().join(format!("quietdb-import-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.csv");
        std::fs::write(&p, "\u{feff}id,name\n1,\"a, b\"\n2,c,extra\n").unwrap();
        let pv = preview(
            &p,
            &CsvOptions {
                delimiter: ',',
                has_header: true,
            },
            10,
        )
        .unwrap();
        assert_eq!(pv.headers, vec!["id", "name", "column_3"]);
        assert_eq!(pv.rows, vec![vec!["1", "a, b"], vec!["2", "c", "extra"]]);
        let pv = preview(
            &p,
            &CsvOptions {
                delimiter: ',',
                has_header: false,
            },
            1,
        )
        .unwrap();
        assert_eq!(pv.headers, vec!["column_1", "column_2"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn builds_multi_row_insert() {
        let rows = vec![
            PendingRow {
                line: 2,
                values: vec![Some("1".into()), None],
            },
            PendingRow {
                line: 3,
                values: vec![Some("2".into()), Some("it's".into())],
            },
        ];
        assert_eq!(
            insert_sql(Dialect::Postgres, "\"public\".\"t\"", "\"id\", \"name\"", &rows),
            "INSERT INTO \"public\".\"t\" (\"id\", \"name\") VALUES ('1', NULL), ('2', 'it''s')"
        );
    }
}
