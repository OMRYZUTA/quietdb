//! MySQL driver over the text protocol, so values display exactly as the
//! server formats them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{Column, Conn, Opts, OptsBuilder, SslOpts};
use tokio::sync::Mutex;

use super::{CancelFlag, Canceller, DbSession};
use crate::dialect::Dialect;
use crate::error::{Error, Result};
use crate::format::RowSink;
use crate::model::{
    CatalogColumn, CatalogEntry, ColumnInfo, ColumnMeta, ColumnSource, ConnectionConfig, IndexInfo, SchemaInfo,
    SslMode, StatementResult, TableInfo, TableKind, TableRef, Value, ValueKind,
};
use crate::sqltext;

const D: Dialect = Dialect::Mysql;

pub struct MySession {
    conn: Mutex<Conn>,
    canceller: Arc<MyCanceller>,
}

struct MyCanceller {
    opts: Opts,
    id: u32,
}

#[async_trait]
impl Canceller for MyCanceller {
    async fn cancel(&self) -> Result<()> {
        let mut c = Conn::new(self.opts.clone()).await?;
        c.query_drop(format!("KILL QUERY {}", self.id)).await?;
        let _ = c.disconnect().await;
        Ok(())
    }
}

pub fn is_system_schema(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "mysql" | "information_schema" | "performance_schema" | "sys"
    )
}

/// Binary character set id; text columns use any other collation.
const BINARY_CHARSET: u16 = 63;

fn kind_of(c: &Column) -> ValueKind {
    use ColumnType::*;
    match c.column_type() {
        MYSQL_TYPE_DECIMAL
        | MYSQL_TYPE_NEWDECIMAL
        | MYSQL_TYPE_TINY
        | MYSQL_TYPE_SHORT
        | MYSQL_TYPE_LONG
        | MYSQL_TYPE_FLOAT
        | MYSQL_TYPE_DOUBLE
        | MYSQL_TYPE_LONGLONG
        | MYSQL_TYPE_INT24
        | MYSQL_TYPE_YEAR => ValueKind::Number,
        MYSQL_TYPE_JSON => ValueKind::Json,
        MYSQL_TYPE_TIMESTAMP
        | MYSQL_TYPE_DATE
        | MYSQL_TYPE_TIME
        | MYSQL_TYPE_DATETIME
        | MYSQL_TYPE_NEWDATE
        | MYSQL_TYPE_TIMESTAMP2
        | MYSQL_TYPE_DATETIME2
        | MYSQL_TYPE_TIME2 => ValueKind::Temporal,
        MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_VECTOR => ValueKind::Binary,
        MYSQL_TYPE_VARCHAR
        | MYSQL_TYPE_VAR_STRING
        | MYSQL_TYPE_STRING
        | MYSQL_TYPE_TINY_BLOB
        | MYSQL_TYPE_MEDIUM_BLOB
        | MYSQL_TYPE_LONG_BLOB
        | MYSQL_TYPE_BLOB => {
            if c.character_set() == BINARY_CHARSET
                && !c.flags().intersects(ColumnFlags::ENUM_FLAG | ColumnFlags::SET_FLAG)
            {
                ValueKind::Binary
            } else {
                ValueKind::Text
            }
        }
        MYSQL_TYPE_ENUM | MYSQL_TYPE_SET => ValueKind::Text,
        _ => ValueKind::Other,
    }
}

fn type_name(c: &Column) -> String {
    use ColumnType::*;
    let binary = c.character_set() == BINARY_CHARSET;
    let flags = c.flags();
    let unsigned = if flags.contains(ColumnFlags::UNSIGNED_FLAG) {
        " unsigned"
    } else {
        ""
    };
    let base = match c.column_type() {
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => "decimal",
        MYSQL_TYPE_TINY => "tinyint",
        MYSQL_TYPE_SHORT => "smallint",
        MYSQL_TYPE_INT24 => "mediumint",
        MYSQL_TYPE_LONG => "int",
        MYSQL_TYPE_LONGLONG => "bigint",
        MYSQL_TYPE_FLOAT => "float",
        MYSQL_TYPE_DOUBLE => "double",
        MYSQL_TYPE_YEAR => "year",
        MYSQL_TYPE_JSON => "json",
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => "timestamp",
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => "date",
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => "time",
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => "datetime",
        MYSQL_TYPE_BIT => "bit",
        MYSQL_TYPE_GEOMETRY => "geometry",
        MYSQL_TYPE_VECTOR => "vector",
        MYSQL_TYPE_NULL => "null",
        _ if flags.contains(ColumnFlags::ENUM_FLAG) => "enum",
        _ if flags.contains(ColumnFlags::SET_FLAG) => "set",
        MYSQL_TYPE_ENUM => "enum",
        MYSQL_TYPE_SET => "set",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING => {
            if binary {
                "varbinary"
            } else {
                "varchar"
            }
        }
        MYSQL_TYPE_STRING => {
            if binary {
                "binary"
            } else {
                "char"
            }
        }
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB => {
            if binary {
                "blob"
            } else {
                "text"
            }
        }
        _ => "unknown",
    };
    format!("{base}{unsigned}")
}

fn column_meta(c: &Column) -> ColumnMeta {
    let table = c.org_table_str();
    let col = c.org_name_str();
    let schema = c.schema_str();
    let source = if !table.is_empty() && !col.is_empty() && !schema.is_empty() {
        Some(ColumnSource {
            schema: schema.into_owned(),
            table: table.into_owned(),
            column: col.into_owned(),
        })
    } else {
        None
    };
    ColumnMeta {
        name: c.name_str().into_owned(),
        type_name: type_name(c),
        kind: kind_of(c),
        source,
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("0x");
    for b in bytes {
        s.push_str(&format!("{b:02X}"));
    }
    s
}

fn to_value(kind: ValueKind, v: &mysql_async::Value) -> Value {
    use mysql_async::Value as V;
    match v {
        V::NULL => None,
        V::Bytes(b) if kind == ValueKind::Binary => Some(hex(b)),
        V::Bytes(b) => Some(String::from_utf8(b.clone()).unwrap_or_else(|_| hex(b))),
        V::Int(i) => Some(i.to_string()),
        V::UInt(u) => Some(u.to_string()),
        V::Float(f) => Some(f.to_string()),
        V::Double(f) => Some(f.to_string()),
        other => Some(other.as_sql(true).trim_matches('\'').to_string()),
    }
}

fn lit(s: &str) -> String {
    D.quote_literal(s)
}

impl MySession {
    pub async fn connect(cfg: &ConnectionConfig, password: Option<&str>, database: Option<&str>) -> Result<Self> {
        let ssl = match cfg.ssl_mode {
            SslMode::Disable => None,
            SslMode::Require => Some(
                SslOpts::default()
                    .with_danger_accept_invalid_certs(true)
                    .with_danger_skip_domain_validation(true),
            ),
            SslMode::VerifyFull => Some(SslOpts::default()),
        };
        let base = OptsBuilder::default()
            .ip_or_hostname(cfg.host.clone())
            .tcp_port(cfg.port)
            .user(Some(cfg.user.clone()))
            .pass(password.filter(|p| !p.is_empty()).map(str::to_string))
            .prefer_socket(false)
            // Report matched rather than changed rows, so an UPDATE that sets a
            // value to itself still counts as hitting its row.
            .client_found_rows(true)
            .ssl_opts(ssl);
        let db = database.filter(|d| !d.is_empty()).unwrap_or(cfg.database.as_str());
        let mut init = vec!["SET NAMES utf8mb4".to_string()];
        if cfg.read_only {
            init.push("SET SESSION TRANSACTION READ ONLY".into());
        }
        let opts: Opts = base
            .clone()
            .db_name((!db.is_empty()).then(|| db.to_string()))
            .init(init)
            .into();
        let conn = tokio::time::timeout(Duration::from_secs(10), Conn::new(opts))
            .await
            .map_err(|_| Error::Db(format!("Timed out connecting to {}:{}", cfg.host, cfg.port)))??;
        let canceller = Arc::new(MyCanceller {
            opts: base.into(),
            id: conn.id(),
        });
        Ok(MySession {
            conn: Mutex::new(conn),
            canceller,
        })
    }

    async fn meta(&self, sql: &str) -> Result<Vec<Vec<Value>>> {
        let mut conn = self.conn.lock().await;
        let mut res = conn.query_iter(sql).await?;
        let mut out = Vec::new();
        while let Some(row) = res.next().await? {
            out.push(
                (0..row.len())
                    .map(|i| row.as_ref(i).and_then(|v| to_value(ValueKind::Text, v)))
                    .collect(),
            );
        }
        res.drop_result().await?;
        Ok(out)
    }
}

#[async_trait]
impl DbSession for MySession {
    fn dialect(&self) -> Dialect {
        D
    }

    fn canceller(&self) -> Arc<dyn Canceller> {
        self.canceller.clone()
    }

    async fn run(&self, sql: &str, max_rows: usize) -> Result<StatementResult> {
        let mut conn = self.conn.lock().await;
        let started = Instant::now();
        // Like JDBC setMaxRows: the server stops after max_rows + 1 rows of a
        // top-level SELECT without changing its semantics.
        let limit = sqltext::is_pure_read(sql, D);
        if limit {
            conn.query_drop(format!("SET SESSION sql_select_limit = {}", max_rows + 1))
                .await?;
        }
        let result = async {
            let mut res = conn.query_iter(sql).await?;
            let columns: Vec<ColumnMeta> = res.columns_ref().iter().map(column_meta).collect();
            let kinds: Vec<ValueKind> = columns.iter().map(|c| c.kind).collect();
            let mut rows = Vec::new();
            let mut truncated = false;
            while let Some(row) = res.next().await? {
                if rows.len() < max_rows {
                    rows.push(
                        (0..row.len())
                            .map(|i| row.as_ref(i).and_then(|v| to_value(kinds[i], v)))
                            .collect(),
                    );
                } else {
                    truncated = true;
                }
            }
            let affected = if columns.is_empty() {
                res.affected_rows()
            } else {
                rows.len() as u64
            };
            res.drop_result().await?;
            Ok::<_, Error>(StatementResult {
                sql: sql.to_string(),
                columns,
                rows,
                truncated,
                affected: Some(affected),
                elapsed_ms: started.elapsed().as_millis() as u64,
                rerunnable: limit,
                edit_target: None,
                not_editable_reason: None,
            })
        }
        .await;
        if limit {
            let _ = conn.query_drop("SET SESSION sql_select_limit = DEFAULT").await;
        }
        result
    }

    async fn execute(&self, sql: &str) -> Result<u64> {
        let mut conn = self.conn.lock().await;
        let res = conn.query_iter(sql).await?;
        let n = res.affected_rows();
        res.drop_result().await?;
        Ok(n)
    }

    async fn stream(&self, sql: &str, sink: &mut dyn RowSink, cancel: &CancelFlag) -> Result<u64> {
        let mut conn = self.conn.lock().await;
        let mut res = conn.query_iter(sql).await?;
        let columns: Vec<ColumnMeta> = res.columns_ref().iter().map(column_meta).collect();
        let kinds: Vec<ValueKind> = columns.iter().map(|c| c.kind).collect();
        sink.columns(&columns)?;
        let mut count = 0u64;
        let mut cancel_sent = false;
        let mut buf: Vec<Value> = Vec::with_capacity(kinds.len());
        loop {
            let row = match res.next().await {
                Ok(Some(r)) => r,
                Ok(None) => break,
                Err(_) if cancel_sent => break,
                Err(e) => return Err(e.into()),
            };
            if cancel_sent {
                continue;
            }
            buf.clear();
            buf.extend((0..row.len()).map(|i| row.as_ref(i).and_then(|v| to_value(kinds[i], v))));
            if let Err(e) = sink.row(&buf) {
                let _ = self.canceller.cancel().await;
                let _ = res.drop_result().await;
                return Err(e);
            }
            count += 1;
            if count.is_multiple_of(1000) && cancel.is_cancelled() {
                cancel_sent = true;
                let _ = self.canceller.cancel().await;
            }
        }
        let _ = res.drop_result().await;
        if cancel_sent || cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        sink.finish()?;
        Ok(count)
    }

    async fn databases(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn schemas(&self) -> Result<Vec<SchemaInfo>> {
        let rows = self
            .meta("SELECT schema_name FROM information_schema.schemata ORDER BY schema_name")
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
            "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = {} ORDER BY table_name",
            lit(schema)
        );
        Ok(self
            .meta(&sql)
            .await?
            .into_iter()
            .filter_map(|r| {
                let kind = if r[1].as_deref().is_some_and(|t| t.contains("VIEW")) {
                    TableKind::View
                } else {
                    TableKind::Table
                };
                Some(TableInfo {
                    name: r[0].clone()?,
                    kind,
                })
            })
            .collect())
    }

    async fn columns(&self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>> {
        let pk_sql = format!(
            "SELECT column_name FROM information_schema.key_column_usage \
             WHERE constraint_name = 'PRIMARY' AND table_schema = {} AND table_name = {} ORDER BY ordinal_position",
            lit(schema),
            lit(table)
        );
        let pk: Vec<String> = self
            .meta(&pk_sql)
            .await?
            .into_iter()
            .filter_map(|mut r| r.remove(0))
            .collect();
        let sql = format!(
            "SELECT column_name, column_type, is_nullable, column_default FROM information_schema.columns \
             WHERE table_schema = {} AND table_name = {} ORDER BY ordinal_position",
            lit(schema),
            lit(table)
        );
        Ok(self
            .meta(&sql)
            .await?
            .into_iter()
            .filter_map(|r| {
                let name = r[0].clone()?;
                Some(ColumnInfo {
                    pk_position: pk.iter().position(|p| p == &name).map(|p| p as u32 + 1),
                    type_name: r[1].clone().unwrap_or_default(),
                    nullable: r[2].as_deref() == Some("YES"),
                    default: r[3].clone(),
                    name,
                })
            })
            .collect())
    }

    async fn indexes(&self, schema: &str, table: &str) -> Result<Vec<IndexInfo>> {
        let sql = format!(
            "SELECT index_name, non_unique, column_name FROM information_schema.statistics \
             WHERE table_schema = {} AND table_name = {} ORDER BY index_name = 'PRIMARY' DESC, index_name, seq_in_index",
            lit(schema),
            lit(table)
        );
        let mut out: Vec<IndexInfo> = Vec::new();
        for r in self.meta(&sql).await? {
            let Some(name) = r[0].clone() else { continue };
            let col = r[2].clone().unwrap_or_else(|| "(expression)".into());
            match out.last_mut() {
                Some(last) if last.name == name => last.columns.push(col),
                _ => out.push(IndexInfo {
                    primary: name == "PRIMARY",
                    unique: r[1].as_deref() == Some("0"),
                    columns: vec![col],
                    name,
                }),
            }
        }
        Ok(out)
    }

    async fn catalog(&self, include_system: bool, only: Option<&str>) -> Result<Vec<CatalogEntry>> {
        let filter = only
            .map(|s| format!("WHERE t.table_schema = {} ", lit(s)))
            .unwrap_or_default();
        let sql = format!(
            "SELECT t.table_schema, t.table_name, t.table_type, c.column_name, c.column_type \
             FROM information_schema.tables t \
             LEFT JOIN information_schema.columns c ON c.table_schema = t.table_schema AND c.table_name = t.table_name \
             {filter}ORDER BY t.table_schema, t.table_name, c.ordinal_position"
        );
        let mut out: Vec<CatalogEntry> = Vec::new();
        for r in self.meta(&sql).await? {
            let (Some(schema), Some(table)) = (r[0].clone(), r[1].clone()) else {
                continue;
            };
            // A schema asked for by name is shown even when it is a system one.
            if only.is_none() && !include_system && is_system_schema(&schema) {
                continue;
            }
            let kind = if r[2].as_deref().is_some_and(|t| t.contains("VIEW")) {
                TableKind::View
            } else {
                TableKind::Table
            };
            if !out.last().is_some_and(|e| e.schema == schema && e.table == table) {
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
        // Dropping the connection closes it.
    }
}
