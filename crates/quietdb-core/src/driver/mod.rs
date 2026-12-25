//! Engine drivers. Everything above this module talks to a database only
//! through [`DbSession`], so adding an engine (Snowflake next) means one new
//! implementation of that trait plus an [`Engine`] variant.

pub mod mysql;
pub mod postgres;
mod tls;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;

use crate::dialect::Dialect;
use crate::error::{Error, Result};
use crate::format::RowSink;
use crate::model::{
    CatalogEntry, ColumnInfo, ColumnMeta, ConnectionConfig, EditTarget, Engine, IndexInfo, SchemaInfo, StatementResult,
    TableInfo, TableRef,
};
use crate::sqlgen::GeneratedStatement;

/// Cooperative cancellation flag for long-running streams (export, import).
#[derive(Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Interrupts whatever statement a session is running, from outside it.
#[async_trait]
pub trait Canceller: Send + Sync {
    async fn cancel(&self) -> Result<()>;
}

/// One server connection bound to a database. Statements on a session run
/// one at a time; cancelling goes through [`DbSession::canceller`], which does
/// not wait for the running statement.
#[async_trait]
pub trait DbSession: Send + Sync {
    fn dialect(&self) -> Dialect;

    fn canceller(&self) -> Arc<dyn Canceller>;

    /// Runs one statement and keeps at most `max_rows` rows.
    async fn run(&self, sql: &str, max_rows: usize) -> Result<StatementResult>;

    /// Runs one statement without fetching rows; returns rows affected.
    async fn execute(&self, sql: &str) -> Result<u64>;

    /// Streams every row of a statement into `sink`; returns the row count.
    async fn stream(&self, sql: &str, sink: &mut dyn RowSink, cancel: &CancelFlag) -> Result<u64>;

    /// Databases on the server (PostgreSQL); empty for engines without a
    /// database level.
    async fn databases(&self) -> Result<Vec<String>>;
    async fn schemas(&self) -> Result<Vec<SchemaInfo>>;
    async fn tables(&self, schema: &str) -> Result<Vec<TableInfo>>;
    async fn columns(&self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>>;
    async fn indexes(&self, schema: &str, table: &str) -> Result<Vec<IndexInfo>>;
    /// Every table and column, for search everywhere and autocomplete;
    /// only those of `schema` when it is set.
    async fn catalog(&self, include_system: bool, schema: Option<&str>) -> Result<Vec<CatalogEntry>>;

    /// The base table a result's columns come from, as reported by the engine.
    async fn result_source(&self, columns: &[ColumnMeta]) -> Result<Option<TableRef>>;

    async fn close(&self);
}

pub async fn connect(
    cfg: &ConnectionConfig,
    password: Option<&str>,
    database: Option<&str>,
) -> Result<Arc<dyn DbSession>> {
    Ok(match cfg.engine {
        Engine::Postgres | Engine::Cockroach => Arc::new(postgres::PgSession::connect(cfg, password, database).await?),
        Engine::Mysql => Arc::new(mysql::MySession::connect(cfg, password, database).await?),
    })
}

/// Executes statements in one transaction, checking each statement's row
/// count. Any failure rolls everything back. `session` must be dedicated to
/// this call so no other statement interleaves.
pub async fn execute_transaction(session: &dyn DbSession, statements: &[GeneratedStatement]) -> Result<Vec<u64>> {
    session.execute("BEGIN").await?;
    let mut counts = Vec::with_capacity(statements.len());
    for (i, st) in statements.iter().enumerate() {
        let res = session.execute(&st.sql).await.and_then(|n| match st.expect_rows {
            Some(expected) if expected != n => Err(Error::Db(format!(
                "Statement {} affected {n} rows instead of {expected}; the row may have been changed or deleted by someone else.\n{}",
                i + 1,
                st.sql
            ))),
            _ => Ok(n),
        });
        match res {
            Ok(n) => counts.push(n),
            Err(e) => {
                let _ = session.execute("ROLLBACK").await;
                let e = match e {
                    Error::Db(m) if !m.contains(&st.sql) => {
                        Error::Db(format!("{m}\nIn statement {}: {}", i + 1, st.sql))
                    }
                    e => e,
                };
                return Err(e);
            }
        }
    }
    if let Err(e) = session.execute("COMMIT").await {
        let _ = session.execute("ROLLBACK").await;
        return Err(e);
    }
    Ok(counts)
}

/// Builds the edit target for a result: the single base table its columns
/// come from, with primary key columns mapped to result column indexes.
/// Returns the reason when the result cannot be edited.
pub async fn resolve_edit_target(
    session: &dyn DbSession,
    columns: &[ColumnMeta],
    hint: Option<&TableRef>,
) -> std::result::Result<EditTarget, String> {
    if columns.is_empty() {
        return Err("Statement returned no columns".into());
    }
    // A table opened from the explorer is authoritative; otherwise rely on the
    // column origins the engine reports.
    let table = match hint {
        Some(h) => h.clone(),
        None => match session.result_source(columns).await {
            Ok(Some(t)) => t,
            Ok(None) => return Err("Result does not come from a single table".into()),
            Err(e) => return Err(e.to_string()),
        },
    };
    let tables = session.tables(&table.schema).await.map_err(|e| e.to_string())?;
    match tables.iter().find(|t| t.name == table.table) {
        Some(t) if t.kind == crate::model::TableKind::View => {
            return Err(format!("{} is a view", table.table));
        }
        Some(_) => {}
        None => return Err(format!("Table {}.{} not found", table.schema, table.table)),
    }
    let table_columns = session
        .columns(&table.schema, &table.table)
        .await
        .map_err(|e| e.to_string())?;
    let mut pk: Vec<(u32, &str)> = table_columns
        .iter()
        .filter_map(|c| c.pk_position.map(|p| (p, c.name.as_str())))
        .collect();
    pk.sort();
    if pk.is_empty() {
        return Err(format!("{} has no primary key", table.table));
    }
    let column_targets: Vec<Option<String>> = columns
        .iter()
        .map(|c| {
            let name = match &c.source {
                Some(src) if src.schema == table.schema && src.table == table.table => Some(src.column.clone()),
                _ if hint.is_some() => Some(c.name.clone()),
                _ => None,
            };
            name.filter(|n| table_columns.iter().any(|tc| &tc.name == n))
                .filter(|_| c.kind != crate::model::ValueKind::Binary)
        })
        .collect();
    let mut key_columns = Vec::with_capacity(pk.len());
    for (_, name) in &pk {
        let idx = column_targets
            .iter()
            .position(|t| t.as_deref() == Some(*name))
            .ok_or_else(|| format!("Primary key column {name} is not in the result"))?;
        key_columns.push(idx);
    }
    Ok(EditTarget {
        table,
        key_columns,
        column_targets,
    })
}

/// The one base table the sourced columns of a result come from.
pub(crate) fn single_source(columns: &[ColumnMeta]) -> Option<TableRef> {
    let mut found: Option<TableRef> = None;
    for c in columns {
        if let Some(s) = &c.source {
            match &found {
                None => {
                    found = Some(TableRef {
                        schema: s.schema.clone(),
                        table: s.table.clone(),
                    })
                }
                Some(f) if f.schema == s.schema && f.table == s.table => {}
                Some(_) => return None,
            }
        }
    }
    found
}
