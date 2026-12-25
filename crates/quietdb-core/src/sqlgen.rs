//! SQL generation for grid edits. The generated text is shown to the user as
//! a preview and then executed verbatim inside one transaction, so what the
//! user approves is exactly what runs.

use serde::{Deserialize, Serialize};

use crate::dialect::Dialect;
use crate::error::{Error, Result};
use crate::model::{EditTarget, Row, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RowEdit {
    /// Changed cells of an existing row; `original` is the row as fetched.
    #[serde(rename_all = "camelCase")]
    Update { original: Row, changes: Vec<CellChange> },
    /// A new row; only the listed cells are set, the rest take their defaults.
    #[serde(rename_all = "camelCase")]
    Insert { values: Vec<CellChange> },
    #[serde(rename_all = "camelCase")]
    Delete { original: Row },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CellChange {
    /// Result column index.
    pub column: usize,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedStatement {
    pub sql: String,
    /// Rows the statement must affect; anything else rolls the whole batch back
    /// (the row changed or vanished since it was fetched).
    pub expect_rows: Option<u64>,
}

fn target_column(target: &EditTarget, idx: usize) -> Result<&str> {
    target
        .column_targets
        .get(idx)
        .and_then(|c| c.as_deref())
        .ok_or_else(|| {
            Error::invalid(format!(
                "Result column {} is not a column of {}",
                idx + 1,
                target.table.table
            ))
        })
}

fn where_clause(dialect: Dialect, target: &EditTarget, original: &Row) -> Result<String> {
    if target.key_columns.is_empty() {
        return Err(Error::invalid(format!(
            "Table {} has no primary key, so rows cannot be identified safely",
            target.table.table
        )));
    }
    let mut parts = Vec::with_capacity(target.key_columns.len());
    for &k in &target.key_columns {
        let col = target_column(target, k)?;
        let value = original
            .get(k)
            .ok_or_else(|| Error::invalid("Row is shorter than the result columns"))?;
        let Some(value) = value else {
            return Err(Error::invalid(format!("Primary key column {col} is NULL")));
        };
        parts.push(format!(
            "{} = {}",
            dialect.quote_ident(col),
            dialect.quote_literal(value)
        ));
    }
    Ok(parts.join(" AND "))
}

/// Generates the statements for a set of edits, ordered deletes, updates,
/// inserts so that re-inserting a deleted key works.
pub fn generate(dialect: Dialect, target: &EditTarget, edits: &[RowEdit]) -> Result<Vec<GeneratedStatement>> {
    let table = dialect.qualify(&target.table.schema, &target.table.table);
    let mut deletes = Vec::new();
    let mut updates = Vec::new();
    let mut inserts = Vec::new();
    for edit in edits {
        match edit {
            RowEdit::Delete { original } => {
                let w = where_clause(dialect, target, original)?;
                deletes.push(GeneratedStatement {
                    sql: format!("DELETE FROM {table} WHERE {w}"),
                    expect_rows: Some(1),
                });
            }
            RowEdit::Update { original, changes } => {
                if changes.is_empty() {
                    continue;
                }
                let w = where_clause(dialect, target, original)?;
                let mut sets = Vec::with_capacity(changes.len());
                for ch in changes {
                    let col = target_column(target, ch.column)?;
                    sets.push(format!(
                        "{} = {}",
                        dialect.quote_ident(col),
                        dialect.literal_or_null(ch.value.as_deref())
                    ));
                }
                updates.push(GeneratedStatement {
                    sql: format!("UPDATE {table} SET {} WHERE {w}", sets.join(", ")),
                    expect_rows: Some(1),
                });
            }
            RowEdit::Insert { values } => {
                let sql = if values.is_empty() {
                    match dialect {
                        Dialect::Postgres => format!("INSERT INTO {table} DEFAULT VALUES"),
                        Dialect::Mysql => format!("INSERT INTO {table} () VALUES ()"),
                    }
                } else {
                    let mut cols = Vec::with_capacity(values.len());
                    let mut vals = Vec::with_capacity(values.len());
                    for ch in values {
                        cols.push(dialect.quote_ident(target_column(target, ch.column)?));
                        vals.push(dialect.literal_or_null(ch.value.as_deref()));
                    }
                    format!("INSERT INTO {table} ({}) VALUES ({})", cols.join(", "), vals.join(", "))
                };
                inserts.push(GeneratedStatement {
                    sql,
                    expect_rows: Some(1),
                });
            }
        }
    }
    deletes.extend(updates);
    deletes.extend(inserts);
    Ok(deletes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TableRef;

    fn target(keys: Vec<usize>) -> EditTarget {
        EditTarget {
            table: TableRef {
                schema: "public".into(),
                table: "users".into(),
            },
            key_columns: keys,
            column_targets: vec![Some("id".into()), Some("name".into()), Some("note".into()), None],
        }
    }

    fn row(v: &[Option<&str>]) -> Row {
        v.iter().map(|x| x.map(str::to_string)).collect()
    }

    #[test]
    fn generates_update_insert_delete_in_safe_order() {
        let edits = vec![
            RowEdit::Insert {
                values: vec![CellChange {
                    column: 1,
                    value: Some("Zed".into()),
                }],
            },
            RowEdit::Update {
                original: row(&[Some("1"), Some("Ann"), None, Some("x")]),
                changes: vec![
                    CellChange {
                        column: 1,
                        value: Some("O'Neil".into()),
                    },
                    CellChange { column: 2, value: None },
                ],
            },
            RowEdit::Delete {
                original: row(&[Some("2"), Some("Bob"), None, None]),
            },
        ];
        let out = generate(Dialect::Postgres, &target(vec![0]), &edits).unwrap();
        let sql: Vec<&str> = out.iter().map(|s| s.sql.as_str()).collect();
        assert_eq!(
            sql,
            vec![
                "DELETE FROM \"public\".\"users\" WHERE \"id\" = '2'",
                "UPDATE \"public\".\"users\" SET \"name\" = 'O''Neil', \"note\" = NULL WHERE \"id\" = '1'",
                "INSERT INTO \"public\".\"users\" (\"name\") VALUES ('Zed')",
            ]
        );
        assert!(out.iter().all(|s| s.expect_rows == Some(1)));
    }

    #[test]
    fn mysql_quoting_and_composite_keys() {
        let edits = vec![RowEdit::Update {
            original: row(&[Some("1"), Some("a\\b"), None, None]),
            changes: vec![CellChange {
                column: 2,
                value: Some("x\\y".into()),
            }],
        }];
        let out = generate(Dialect::Mysql, &target(vec![0, 1]), &edits).unwrap();
        assert_eq!(
            out[0].sql,
            "UPDATE `public`.`users` SET `note` = 'x\\\\y' WHERE `id` = '1' AND `name` = 'a\\\\b'"
        );
    }

    #[test]
    fn empty_insert_uses_defaults() {
        let edits = vec![RowEdit::Insert { values: vec![] }];
        assert_eq!(
            generate(Dialect::Postgres, &target(vec![0]), &edits).unwrap()[0].sql,
            "INSERT INTO \"public\".\"users\" DEFAULT VALUES"
        );
        assert_eq!(
            generate(Dialect::Mysql, &target(vec![0]), &edits).unwrap()[0].sql,
            "INSERT INTO `public`.`users` () VALUES ()"
        );
    }

    #[test]
    fn refuses_tables_without_key_and_null_keys_and_computed_columns() {
        let upd = vec![RowEdit::Update {
            original: row(&[Some("1"), None, None, None]),
            changes: vec![CellChange { column: 1, value: None }],
        }];
        assert!(
            generate(Dialect::Postgres, &target(vec![]), &upd)
                .unwrap_err()
                .to_string()
                .contains("no primary key")
        );
        let null_key = vec![RowEdit::Delete {
            original: row(&[None, None, None, None]),
        }];
        assert!(
            generate(Dialect::Postgres, &target(vec![0]), &null_key)
                .unwrap_err()
                .to_string()
                .contains("NULL")
        );
        let computed = vec![RowEdit::Update {
            original: row(&[Some("1"), None, None, None]),
            changes: vec![CellChange { column: 3, value: None }],
        }];
        assert!(generate(Dialect::Postgres, &target(vec![0]), &computed).is_err());
    }

    #[test]
    fn deserializes_from_ui_json() {
        let json = r#"[{"kind":"update","original":["1",null],"changes":[{"column":1,"value":"x"}]},{"kind":"insert","values":[]},{"kind":"delete","original":["2",null]}]"#;
        let edits: Vec<RowEdit> = serde_json::from_str(json).unwrap();
        assert_eq!(edits.len(), 3);
    }
}
