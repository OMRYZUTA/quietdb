use serde::{Deserialize, Serialize};

use crate::dialect::Dialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Postgres,
    Cockroach,
    Mysql,
}

impl Engine {
    pub fn dialect(self) -> Dialect {
        match self {
            Engine::Postgres | Engine::Cockroach => Dialect::Postgres,
            Engine::Mysql => Dialect::Mysql,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Engine::Postgres => "PostgreSQL",
            Engine::Cockroach => "CockroachDB",
            Engine::Mysql => "MySQL",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Engine::Postgres => 5432,
            Engine::Cockroach => 26257,
            Engine::Mysql => 3306,
        }
    }

    /// Whether the engine has a database level above schemas (PostgreSQL) or
    /// treats databases and schemas as the same thing (MySQL).
    pub fn has_database_level(self) -> bool {
        !matches!(self, Engine::Mysql)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SslMode {
    /// Plain TCP.
    #[default]
    Disable,
    /// TLS without certificate verification.
    Require,
    /// TLS with certificate and host name verification.
    VerifyFull,
}

/// A saved connection. The password never lives here: it is stored in the
/// macOS Keychain under the connection id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionConfig {
    pub id: String,
    pub name: String,
    pub engine: Engine,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Default database. Empty means the server default.
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub ssl_mode: SslMode,
    #[serde(default)]
    pub read_only: bool,
    /// Color tag shown in the UI, e.g. "red" for production.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub show_system_schemas: bool,
    /// List every database (PostgreSQL) or schema (MySQL) on the server even
    /// when `database` is set. Off by default: a connection to one database
    /// usually only cares about that one.
    #[serde(default)]
    pub show_all_databases: bool,
}

impl ConnectionConfig {
    /// The one database (PostgreSQL) or schema (MySQL) the explorer, search
    /// and completion are limited to, or None when they span the server.
    pub fn database_scope(&self) -> Option<&str> {
        let db = self.database.as_str();
        (!db.is_empty() && !self.show_all_databases).then_some(db)
    }
}

/// Rough category of a column type, used for alignment, JSON output and edit
/// safety. Engines report many concrete types; this is all the UI needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValueKind {
    Number,
    Bool,
    Text,
    Json,
    Temporal,
    Binary,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableRef {
    /// PostgreSQL schema or MySQL database.
    pub schema: String,
    pub table: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnMeta {
    pub name: String,
    pub type_name: String,
    pub kind: ValueKind,
    /// The base table column this result column comes from, when the engine
    /// reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ColumnSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnSource {
    pub schema: String,
    pub table: String,
    pub column: String,
}

pub type Value = Option<String>;
pub type Row = Vec<Value>;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StatementResult {
    pub sql: String,
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Row>,
    /// More rows were available than were fetched.
    pub truncated: bool,
    /// Rows affected (DML) or returned (queries), as reported by the server.
    pub affected: Option<u64>,
    pub elapsed_ms: u64,
    /// The statement only reads, so it can safely run again (to fetch more
    /// rows or refresh after edits).
    #[serde(default)]
    pub rerunnable: bool,
    /// Set when the result can be edited in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_target: Option<EditTarget>,
    /// Why the result cannot be edited, when it looks like table data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_editable_reason: Option<String>,
}

impl StatementResult {
    pub fn has_rows(&self) -> bool {
        !self.columns.is_empty()
    }
}

/// The table a result grid writes back to, with the primary key columns as
/// result column indexes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EditTarget {
    pub table: TableRef,
    /// Index into the result columns for each primary key column.
    pub key_columns: Vec<usize>,
    /// For every result column, the table column it writes to, or None for
    /// computed / foreign columns which are read-only.
    pub column_targets: Vec<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaInfo {
    pub name: String,
    pub system: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TableKind {
    Table,
    View,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    pub name: String,
    pub kind: TableKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub default: Option<String>,
    /// 1-based position inside the primary key, if the column is part of it.
    pub pk_position: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    pub primary: bool,
}

/// One searchable/completable object: a table or one of its columns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub schema: String,
    pub table: String,
    pub kind: TableKind,
    pub columns: Vec<CatalogColumn>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogColumn {
    pub name: String,
    pub type_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(database: &str, show_all_databases: bool) -> ConnectionConfig {
        ConnectionConfig {
            id: "a".into(),
            name: "a".into(),
            engine: Engine::Postgres,
            host: "localhost".into(),
            port: 5432,
            user: "u".into(),
            database: database.into(),
            ssl_mode: SslMode::Disable,
            read_only: false,
            color: None,
            show_system_schemas: false,
            show_all_databases,
        }
    }

    #[test]
    fn database_scope_follows_database_and_setting() {
        assert_eq!(cfg("shop_db", false).database_scope(), Some("shop_db"));
        assert_eq!(cfg("shop_db", true).database_scope(), None);
        assert_eq!(cfg("", false).database_scope(), None);
        assert_eq!(cfg("", true).database_scope(), None);
    }

    #[test]
    fn saved_connections_without_the_setting_are_scoped() {
        let json =
            r#"{"id":"a","name":"a","engine":"cockroach","host":"h","port":26257,"user":"root","database":"shop_db"}"#;
        let c: ConnectionConfig = serde_json::from_str(json).unwrap();
        assert!(!c.show_all_databases);
        assert_eq!(c.database_scope(), Some("shop_db"));
    }
}
