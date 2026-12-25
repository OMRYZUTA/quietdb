//! PostgreSQL wire driver (PostgreSQL and CockroachDB).
//!
//! Results come through the simple query protocol, so every value arrives in
//! the server's own text form: custom types, arrays, ranges and extension types
//! display exactly as `psql` shows them. The statement is also prepared (not
//! executed) first to learn column types and base-table origins.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{StreamExt, pin_mut};
use tokio::sync::Mutex;
use tokio_postgres::types::Type;
use tokio_postgres::{CancelToken, Client, NoTls, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

use super::{CancelFlag, Canceller, DbSession, tls};
use crate::dialect::Dialect;
use crate::error::{Error, Result};
use crate::format::RowSink;
use crate::model::{
    CatalogColumn, CatalogEntry, ColumnInfo, ColumnMeta, ColumnSource, ConnectionConfig, Engine, IndexInfo, SchemaInfo,
    SslMode, StatementResult, TableInfo, TableKind, TableRef, Value, ValueKind,
};
use crate::sqltext;

const D: Dialect = Dialect::Postgres;

/// Where a table's columns come from: schema, table and attnum -> column name.
type TableOrigin = (String, String, HashMap<i16, String>);

pub struct PgSession {
    client: Client,
    /// Serialises statements so a prepare + run pair is never interleaved.
    lock: Mutex<()>,
    canceller: Arc<PgCanceller>,
    engine: Engine,
    /// Table OID -> (schema, table, attnum -> column name).
    origins: Mutex<HashMap<u32, Option<TableOrigin>>>,
}

struct PgCanceller {
    token: CancelToken,
    tls: Option<rustls::ClientConfig>,
}

#[async_trait]
impl Canceller for PgCanceller {
    async fn cancel(&self) -> Result<()> {
        match &self.tls {
            None => self.token.cancel_query(NoTls).await?,
            Some(cfg) => self.token.cancel_query(MakeRustlsConnect::new(cfg.clone())).await?,
        }
        Ok(())
    }
}

pub fn is_system_schema(name: &str) -> bool {
    matches!(
        name,
        "pg_catalog" | "information_schema" | "crdb_internal" | "pg_extension" | "pg_toast"
    ) || name.starts_with("pg_temp_")
        || name.starts_with("pg_toast_temp_")
}

fn kind_of(t: &Type) -> ValueKind {
    match *t {
        Type::INT2 | Type::INT4 | Type::INT8 | Type::FLOAT4 | Type::FLOAT8 | Type::NUMERIC | Type::OID => {
            ValueKind::Number
        }
        Type::BOOL => ValueKind::Bool,
        Type::JSON | Type::JSONB => ValueKind::Json,
        Type::DATE | Type::TIME | Type::TIMETZ | Type::TIMESTAMP | Type::TIMESTAMPTZ | Type::INTERVAL => {
            ValueKind::Temporal
        }
        Type::BYTEA => ValueKind::Binary,
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UUID | Type::CHAR => ValueKind::Text,
        _ => ValueKind::Other,
    }
}

fn display_value(kind: ValueKind, v: Option<&str>) -> Value {
    v.map(|s| match (kind, s) {
        (ValueKind::Bool, "t") => "true".to_string(),
        (ValueKind::Bool, "f") => "false".to_string(),
        _ => s.to_string(),
    })
}

fn is_cancel(e: &tokio_postgres::Error) -> bool {
    e.code() == Some(&tokio_postgres::error::SqlState::QUERY_CANCELED)
}

fn lit(s: &str) -> String {
    D.quote_literal(s)
}

impl PgSession {
    pub async fn connect(cfg: &ConnectionConfig, password: Option<&str>, database: Option<&str>) -> Result<Self> {
        let mut c = tokio_postgres::Config::new();
        c.host(&cfg.host)
            .port(cfg.port)
            .user(&cfg.user)
            .application_name("QuietDB")
            .connect_timeout(Duration::from_secs(10));
        if let Some(p) = password.filter(|p| !p.is_empty()) {
            c.password(p);
        }
        let db = database.filter(|d| !d.is_empty()).unwrap_or(cfg.database.as_str());
        if !db.is_empty() {
            c.dbname(db);
        }
        let (client, tls_cfg) = match cfg.ssl_mode {
            SslMode::Disable => {
                c.ssl_mode(tokio_postgres::config::SslMode::Disable);
                let (client, conn) = c.connect(NoTls).await?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                (client, None)
            }
            mode => {
                c.ssl_mode(tokio_postgres::config::SslMode::Require);
                let tls_cfg = if mode == SslMode::VerifyFull {
                    tls::verifying_config()?
                } else {
                    tls::encrypt_only_config()?
                };
                let (client, conn) = c.connect(MakeRustlsConnect::new(tls_cfg.clone())).await?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                (client, Some(tls_cfg))
            }
        };
        if cfg.read_only {
            client.batch_execute("SET default_transaction_read_only = on").await?;
        }
        let canceller = Arc::new(PgCanceller {
            token: client.cancel_token(),
            tls: tls_cfg,
        });
        Ok(PgSession {
            client,
            lock: Mutex::new(()),
            canceller,
            engine: cfg.engine,
            origins: Mutex::new(HashMap::new()),
        })
    }

    /// Runs an introspection query and returns rows of text values.
    async fn meta(&self, sql: &str) -> Result<Vec<Vec<Value>>> {
        let _g = self.lock.lock().await;
        self.meta_unlocked(sql).await
    }

    async fn meta_unlocked(&self, sql: &str) -> Result<Vec<Vec<Value>>> {
        let msgs = self.client.simple_query(sql).await?;
        Ok(msgs
            .into_iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::Row(r) => Some((0..r.len()).map(|i| r.get(i).map(str::to_string)).collect()),
                _ => None,
            })
            .collect())
    }

    /// Column metadata from preparing the statement. Falls back to names only
    /// when the statement cannot be prepared.
    async fn describe(&self, sql: &str) -> Option<Vec<(String, Type, Option<u32>, Option<i16>)>> {
        let st = self.client.prepare(sql).await.ok()?;
        Some(
            st.columns()
                .iter()
                .map(|c| (c.name().to_string(), c.type_().clone(), c.table_oid(), c.column_id()))
                .collect(),
        )
    }

    async fn origin_names(&self, oids: &[u32]) -> HashMap<u32, TableOrigin> {
        let mut cache = self.origins.lock().await;
        let missing: Vec<u32> = oids.iter().copied().filter(|o| !cache.contains_key(o)).collect();
        if !missing.is_empty() {
            let list = missing.iter().map(|o| o.to_string()).collect::<Vec<_>>().join(",");
            let sql = format!(
                "SELECT c.oid::int8, n.nspname, c.relname, a.attnum::int4, a.attname \
                 FROM pg_catalog.pg_class c \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 \
                 WHERE c.oid IN ({list})"
            );
            for o in &missing {
                cache.insert(*o, None);
            }
            if let Ok(rows) = self.meta_unlocked(&sql).await {
                for r in rows {
                    let (Some(oid), Some(schema), Some(table), Some(num), Some(col)) = (
                        r[0].as_deref(),
                        r[1].clone(),
                        r[2].clone(),
                        r[3].as_deref(),
                        r[4].clone(),
                    ) else {
                        continue;
                    };
                    let (Ok(oid), Ok(num)) = (oid.parse::<u32>(), num.parse::<i16>()) else {
                        continue;
                    };
                    let entry = cache.entry(oid).or_insert(None);
                    let e = entry.get_or_insert_with(|| (schema, table, HashMap::new()));
                    e.2.insert(num, col);
                }
            }
        }
        oids.iter()
            .filter_map(|o| cache.get(o).cloned().flatten().map(|v| (*o, v)))
            .collect()
    }
}

#[async_trait]
impl DbSession for PgSession {
    fn dialect(&self) -> Dialect {
        D
    }

    fn canceller(&self) -> Arc<dyn Canceller> {
        self.canceller.clone()
    }

    async fn run(&self, sql: &str, max_rows: usize) -> Result<StatementResult> {
        let _g = self.lock.lock().await;
        let started = Instant::now();
        let described = self.describe(sql).await;
        let pure_read = sqltext::is_pure_read(sql, D);

        let stream = self.client.simple_query_raw(sql).await?;
        pin_mut!(stream);
        let mut names: Option<Vec<String>> = None;
        let mut rows = Vec::new();
        let mut truncated = false;
        let mut affected = None;
        let mut cancel_sent = false;
        let mut kinds: Vec<ValueKind> = Vec::new();
        while let Some(msg) = stream.next().await {
            match msg {
                Ok(SimpleQueryMessage::RowDescription(cols)) => {
                    names = Some(cols.iter().map(|c| c.name().to_string()).collect());
                    kinds = match &described {
                        Some(d) if d.len() == cols.len() => d.iter().map(|c| kind_of(&c.1)).collect(),
                        _ => vec![ValueKind::Other; cols.len()],
                    };
                }
                Ok(SimpleQueryMessage::Row(r)) => {
                    if rows.len() < max_rows {
                        rows.push(
                            (0..r.len())
                                .map(|i| display_value(kinds.get(i).copied().unwrap_or(ValueKind::Other), r.get(i)))
                                .collect(),
                        );
                    } else {
                        truncated = true;
                        if pure_read && !cancel_sent {
                            // Stop the server from sending the rest of a big result.
                            cancel_sent = true;
                            let _ = self.canceller.cancel().await;
                        }
                    }
                }
                Ok(SimpleQueryMessage::CommandComplete(n)) => affected = Some(n),
                Ok(_) => {}
                Err(e) if cancel_sent && is_cancel(&e) => {
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        if cancel_sent && affected.is_some() {
            // The statement finished before the cancel landed. PostgreSQL drops
            // cancels for idle sessions; give it a moment so the request cannot
            // hit the next statement.
            tokio::time::sleep(Duration::from_millis(30)).await;
        }

        let mut columns = Vec::new();
        if let Some(names) = names {
            let described = described.filter(|d| d.len() == names.len());
            let oids: Vec<u32> = described
                .iter()
                .flatten()
                .filter_map(|c| c.2.filter(|o| *o != 0))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let origins = if oids.is_empty() {
                HashMap::new()
            } else {
                self.origin_names(&oids).await
            };
            for (i, name) in names.into_iter().enumerate() {
                let (type_name, kind, source) = match described.as_ref().map(|d| &d[i]) {
                    Some((_, t, oid, attnum)) => {
                        let source = match (oid, attnum) {
                            (Some(oid), Some(num)) if *oid != 0 && *num > 0 => {
                                origins.get(oid).and_then(|(s, t, cols)| {
                                    cols.get(num).map(|c| ColumnSource {
                                        schema: s.clone(),
                                        table: t.clone(),
                                        column: c.clone(),
                                    })
                                })
                            }
                            _ => None,
                        };
                        (t.name().to_string(), kind_of(t), source)
                    }
                    None => (String::new(), ValueKind::Other, None),
                };
                columns.push(ColumnMeta {
                    name,
                    type_name,
                    kind,
                    source,
                });
            }
        }
        Ok(StatementResult {
            sql: sql.to_string(),
            columns,
            rows,
            truncated,
            affected,
            elapsed_ms: started.elapsed().as_millis() as u64,
            rerunnable: sqltext::is_pure_read(sql, D),
            edit_target: None,
            not_editable_reason: None,
        })
    }

    async fn execute(&self, sql: &str) -> Result<u64> {
        let _g = self.lock.lock().await;
        let msgs = self.client.simple_query(sql).await?;
        Ok(msgs
            .iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::CommandComplete(n) => Some(*n),
                _ => None,
            })
            .next_back()
            .unwrap_or(0))
    }

    async fn stream(&self, sql: &str, sink: &mut dyn RowSink, cancel: &CancelFlag) -> Result<u64> {
        let _g = self.lock.lock().await;
        let described = self.describe(sql).await;
        let stream = self.client.simple_query_raw(sql).await?;
        pin_mut!(stream);
        let mut kinds = Vec::new();
        let mut count = 0u64;
        let mut cancel_sent = false;
        let mut buf: Vec<Value> = Vec::new();
        while let Some(msg) = stream.next().await {
            match msg {
                Ok(SimpleQueryMessage::RowDescription(cols)) => {
                    let metas: Vec<ColumnMeta> = cols
                        .iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let t = described
                                .as_ref()
                                .filter(|d| d.len() == cols.len())
                                .map(|d| d[i].1.clone());
                            ColumnMeta {
                                name: c.name().to_string(),
                                type_name: t.as_ref().map(|t| t.name().to_string()).unwrap_or_default(),
                                kind: t.as_ref().map(kind_of).unwrap_or(ValueKind::Other),
                                source: None,
                            }
                        })
                        .collect();
                    kinds = metas.iter().map(|m| m.kind).collect();
                    sink.columns(&metas)?;
                }
                Ok(SimpleQueryMessage::Row(r)) => {
                    if cancel_sent {
                        continue;
                    }
                    buf.clear();
                    buf.extend(
                        (0..r.len())
                            .map(|i| display_value(kinds.get(i).copied().unwrap_or(ValueKind::Other), r.get(i))),
                    );
                    if let Err(e) = sink.row(&buf) {
                        let _ = self.canceller.cancel().await;
                        drain(&mut stream).await;
                        return Err(e);
                    }
                    count += 1;
                    if count.is_multiple_of(1000) && cancel.is_cancelled() {
                        cancel_sent = true;
                        let _ = self.canceller.cancel().await;
                    }
                }
                Ok(_) => {}
                Err(e) if cancel_sent && is_cancel(&e) => break,
                Err(e) => return Err(e.into()),
            }
        }
        if cancel_sent || cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        sink.finish()?;
        Ok(count)
    }

    async fn databases(&self) -> Result<Vec<String>> {
        let rows = self
            .meta(
                "SELECT datname FROM pg_catalog.pg_database WHERE NOT datistemplate AND datallowconn ORDER BY datname",
            )
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|mut r| r.remove(0))
            .filter(|d| !(self.engine == Engine::Cockroach && d == "system"))
            .collect())
    }

    async fn schemas(&self) -> Result<Vec<SchemaInfo>> {
        let rows = self
            .meta("SELECT nspname FROM pg_catalog.pg_namespace ORDER BY nspname")
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|mut r| r.remove(0))
            .map(|name| SchemaInfo {
                system: is_system_schema(&name),
                name,
            })
            .collect())
    }

    async fn tables(&self, schema: &str) -> Result<Vec<TableInfo>> {
        let sql = format!(
            "SELECT c.relname, c.relkind::text FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = {} AND c.relkind IN ('r','p','v','m','f') ORDER BY c.relname",
            lit(schema)
        );
        Ok(self
            .meta(&sql)
            .await?
            .into_iter()
            .filter_map(|r| {
                let name = r[0].clone()?;
                let kind = if matches!(r[1].as_deref(), Some("v") | Some("m")) {
                    TableKind::View
                } else {
                    TableKind::Table
                };
                Some(TableInfo { name, kind })
            })
            .collect())
    }

    async fn columns(&self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>> {
        let cols_sql = format!(
            "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), (NOT a.attnotnull)::text, \
                    pg_catalog.pg_get_expr(d.adbin, d.adrelid) \
             FROM pg_catalog.pg_attribute a \
             JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE n.nspname = {} AND c.relname = {} AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            lit(schema),
            lit(table)
        );
        let pk = primary_key(self, schema, table).await?;
        let rows = self.meta(&cols_sql).await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let name = r[0].clone()?;
                // CockroachDB exposes its implicit row id as a hidden column.
                if self.engine == Engine::Cockroach && name == "rowid" && r[3].as_deref() == Some("unique_rowid()") {
                    return None;
                }
                Some(ColumnInfo {
                    pk_position: pk.iter().position(|p| p == &name).map(|p| p as u32 + 1),
                    type_name: r[1].clone().unwrap_or_default(),
                    nullable: matches!(r[2].as_deref(), Some("true") | Some("t")),
                    default: r[3].clone(),
                    name,
                })
            })
            .collect())
    }

    async fn indexes(&self, schema: &str, table: &str) -> Result<Vec<IndexInfo>> {
        let sql = format!(
            "SELECT indexname, indexdef FROM pg_catalog.pg_indexes WHERE schemaname = {} AND tablename = {} ORDER BY indexname",
            lit(schema),
            lit(table)
        );
        let pk_name = self
            .meta(&format!(
                "SELECT constraint_name FROM information_schema.table_constraints \
                 WHERE constraint_type = 'PRIMARY KEY' AND table_schema = {} AND table_name = {}",
                lit(schema),
                lit(table)
            ))
            .await?
            .into_iter()
            .find_map(|mut r| r.remove(0));
        Ok(self
            .meta(&sql)
            .await?
            .into_iter()
            .filter_map(|r| {
                let name = r[0].clone()?;
                let def = r[1].clone().unwrap_or_default();
                Some(IndexInfo {
                    primary: pk_name.as_deref() == Some(name.as_str()),
                    unique: def.contains("UNIQUE INDEX"),
                    columns: index_columns(&def),
                    name,
                })
            })
            .collect())
    }

    async fn catalog(&self, include_system: bool, only: Option<&str>) -> Result<Vec<CatalogEntry>> {
        let filter = only.map(|s| format!("AND n.nspname = {} ", lit(s))).unwrap_or_default();
        let sql = format!(
            "SELECT n.nspname, c.relname, c.relkind::text, a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod) \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
             WHERE c.relkind IN ('r','p','v','m','f') {filter}\
             ORDER BY n.nspname, c.relname, a.attnum"
        );
        let rows = self.meta(&sql).await?;
        let mut out: Vec<CatalogEntry> = Vec::new();
        for r in rows {
            let (Some(schema), Some(table)) = (r[0].clone(), r[1].clone()) else {
                continue;
            };
            // A schema asked for by name is shown even when it is a system one.
            if only.is_none() && !include_system && is_system_schema(&schema) {
                continue;
            }
            let kind = if matches!(r[2].as_deref(), Some("v") | Some("m")) {
                TableKind::View
            } else {
                TableKind::Table
            };
            let same = out.last().is_some_and(|e| e.schema == schema && e.table == table);
            if !same {
                out.push(CatalogEntry {
                    schema,
                    table,
                    kind,
                    columns: Vec::new(),
                });
            }
            if let Some(col) = r[3].clone() {
                out.last_mut().unwrap().columns.push(CatalogColumn {
                    name: col,
                    type_name: r[4].clone().unwrap_or_default(),
                });
            }
        }
        Ok(out)
    }

    async fn result_source(&self, columns: &[ColumnMeta]) -> Result<Option<TableRef>> {
        Ok(super::single_source(columns))
    }

    async fn close(&self) {
        // Dropping the client closes the connection; nothing to flush.
    }
}

async fn primary_key(s: &PgSession, schema: &str, table: &str) -> Result<Vec<String>> {
    let sql = format!(
        "SELECT kcu.column_name FROM information_schema.table_constraints tc \
         JOIN information_schema.key_column_usage kcu \
           ON kcu.constraint_name = tc.constraint_name AND kcu.constraint_schema = tc.constraint_schema \
          AND kcu.table_name = tc.table_name \
         WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = {} AND tc.table_name = {} \
         ORDER BY kcu.ordinal_position",
        lit(schema),
        lit(table)
    );
    Ok(s.meta(&sql)
        .await?
        .into_iter()
        .filter_map(|mut r| r.remove(0))
        .collect())
}

/// Column list from an index definition: the outermost parenthesised group
/// after `USING method` (or after the table name).
fn index_columns(def: &str) -> Vec<String> {
    let Some(open) = def.find(" (").map(|i| i + 1) else {
        return Vec::new();
    };
    let mut depth = 0;
    let mut end = None;
    for (i, ch) in def[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(end) = end else { return Vec::new() };
    let inner = &def[open + 1..end];
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for ch in inner.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch)
            }
            ')' => {
                depth -= 1;
                cur.push(ch)
            }
            ',' if depth == 0 => parts.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }
    parts
}

async fn drain<S>(stream: &mut std::pin::Pin<&mut S>)
where
    S: futures_util::Stream<Item = std::result::Result<SimpleQueryMessage, tokio_postgres::Error>>,
{
    while let Some(m) = stream.next().await {
        if m.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_index_columns() {
        assert_eq!(
            index_columns("CREATE UNIQUE INDEX a ON public.t USING btree (id, lower(name))"),
            vec!["id", "lower(name)"]
        );
        assert_eq!(
            index_columns("CREATE INDEX t_idx ON db.public.t (\"Name\" ASC) STORING (x)"),
            vec!["\"Name\" ASC"]
        );
        assert!(index_columns("garbage").is_empty());
    }

    #[test]
    fn system_schemas() {
        assert!(is_system_schema("pg_catalog"));
        assert!(is_system_schema("pg_temp_3"));
        assert!(!is_system_schema("public"));
    }
}
