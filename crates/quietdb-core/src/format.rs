//! Row formatters shared by clipboard copy and streaming export. Every format
//! is written incrementally so exporting a large table never holds it in
//! memory.

use std::io::Write;

use serde::{Deserialize, Serialize};

use crate::dialect::Dialect;
use crate::error::Result;
use crate::model::{ColumnMeta, Value, ValueKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Tsv,
    Csv,
    Json,
    Sql,
    Markdown,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Tsv => "tsv",
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Sql => "sql",
            Format::Markdown => "md",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatOptions {
    pub format: Format,
    /// Header row for CSV / TSV. Markdown always has one; JSON and SQL use names.
    #[serde(default = "default_true")]
    pub header: bool,
    /// Target table for SQL INSERT output, already qualified and quoted.
    #[serde(default)]
    pub table: Option<String>,
    #[serde(default = "default_dialect")]
    pub dialect: Dialect,
}

fn default_true() -> bool {
    true
}

fn default_dialect() -> Dialect {
    Dialect::Postgres
}

/// Receives rows one by one. Implemented by format writers and by anything
/// else that consumes a streamed result.
pub trait RowSink: Send {
    fn columns(&mut self, columns: &[ColumnMeta]) -> Result<()>;
    fn row(&mut self, row: &[Value]) -> Result<()>;
    fn finish(&mut self) -> Result<()>;
}

pub struct FormatWriter<W: Write + Send> {
    out: W,
    opts: FormatOptions,
    columns: Vec<ColumnMeta>,
    rows: u64,
}

impl<W: Write + Send> FormatWriter<W> {
    pub fn new(out: W, opts: FormatOptions) -> Self {
        FormatWriter {
            out,
            opts,
            columns: Vec::new(),
            rows: 0,
        }
    }

    pub fn rows_written(&self) -> u64 {
        self.rows
    }

    pub fn into_inner(self) -> W {
        self.out
    }

    /// RFC 4180 record: fields quoted only when they contain the delimiter,
    /// a quote or a line break.
    fn write_delimited(&mut self, record: &[&str]) -> Result<()> {
        let delim = if self.opts.format == Format::Csv { ',' } else { '\t' };
        let mut line = String::new();
        for (i, field) in record.iter().enumerate() {
            if i > 0 {
                line.push(delim);
            }
            if field.contains([delim, '"', '\n', '\r']) {
                line.push('"');
                line.push_str(&field.replace('"', "\"\""));
                line.push('"');
            } else {
                line.push_str(field);
            }
        }
        line.push('\n');
        self.out.write_all(line.as_bytes())?;
        Ok(())
    }

    fn table_name(&self) -> String {
        self.opts
            .table
            .clone()
            .unwrap_or_else(|| self.opts.dialect.quote_ident("table"))
    }
}

/// Whether `s` is a valid JSON number, so it can be written unquoted.
fn is_json_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    if i >= b.len() {
        return false;
    }
    if b[i] == b'0' {
        i += 1;
    } else if b[i].is_ascii_digit() {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == b.len()
}

fn json_value(kind: ValueKind, v: &Value) -> String {
    match v {
        None => "null".into(),
        Some(s) => match kind {
            ValueKind::Number if is_json_number(s) => s.clone(),
            ValueKind::Bool => match s.as_str() {
                "t" | "true" | "1" => "true".into(),
                "f" | "false" | "0" => "false".into(),
                _ => serde_json::to_string(s).unwrap_or_default(),
            },
            ValueKind::Json if serde_json::from_str::<serde::de::IgnoredAny>(s).is_ok() => {
                // Re-serialise to keep the output on one line per row.
                serde_json::from_str::<serde_json::Value>(s)
                    .map(|j| j.to_string())
                    .unwrap_or_else(|_| s.clone())
            }
            _ => serde_json::to_string(s).unwrap_or_default(),
        },
    }
}

fn sql_value(dialect: Dialect, kind: ValueKind, v: &Value) -> String {
    match v {
        None => "NULL".into(),
        Some(s) if kind == ValueKind::Number && is_json_number(s) => s.clone(),
        Some(s) => dialect.quote_literal(s),
    }
}

fn markdown_cell(v: &Value) -> String {
    match v {
        None => "NULL".into(),
        Some(s) => s
            .replace('\\', "\\\\")
            .replace('|', "\\|")
            .replace("\r\n", "<br>")
            .replace('\n', "<br>"),
    }
}

impl<W: Write + Send> RowSink for FormatWriter<W> {
    fn columns(&mut self, columns: &[ColumnMeta]) -> Result<()> {
        self.columns = columns.to_vec();
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        match self.opts.format {
            Format::Csv | Format::Tsv => {
                if self.opts.header {
                    self.write_delimited(&names)?;
                }
            }
            Format::Json => self.out.write_all(b"[")?,
            Format::Markdown => {
                let head: Vec<String> = names.iter().map(|n| markdown_cell(&Some(n.to_string()))).collect();
                writeln!(self.out, "| {} |", head.join(" | "))?;
                let sep: Vec<String> = columns
                    .iter()
                    .map(|c| {
                        if c.kind == ValueKind::Number {
                            "---:".to_string()
                        } else {
                            "---".to_string()
                        }
                    })
                    .collect();
                writeln!(self.out, "| {} |", sep.join(" | "))?;
            }
            Format::Sql => {}
        }
        Ok(())
    }

    fn row(&mut self, row: &[Value]) -> Result<()> {
        match self.opts.format {
            Format::Csv | Format::Tsv => {
                let rec: Vec<&str> = row.iter().map(|v| v.as_deref().unwrap_or("")).collect();
                self.write_delimited(&rec)?;
            }
            Format::Json => {
                if self.rows > 0 {
                    self.out.write_all(b",")?;
                }
                self.out.write_all(b"\n  {")?;
                for (i, (col, v)) in self.columns.iter().zip(row).enumerate() {
                    if i > 0 {
                        self.out.write_all(b", ")?;
                    }
                    write!(
                        self.out,
                        "{}: {}",
                        serde_json::to_string(&col.name)?,
                        json_value(col.kind, v)
                    )?;
                }
                self.out.write_all(b"}")?;
            }
            Format::Sql => {
                let d = self.opts.dialect;
                let cols: Vec<String> = self.columns.iter().map(|c| d.quote_ident(&c.name)).collect();
                let vals: Vec<String> = self
                    .columns
                    .iter()
                    .zip(row)
                    .map(|(c, v)| sql_value(d, c.kind, v))
                    .collect();
                writeln!(
                    self.out,
                    "INSERT INTO {} ({}) VALUES ({});",
                    self.table_name(),
                    cols.join(", "),
                    vals.join(", ")
                )?;
            }
            Format::Markdown => {
                let cells: Vec<String> = row.iter().map(markdown_cell).collect();
                writeln!(self.out, "| {} |", cells.join(" | "))?;
            }
        }
        self.rows += 1;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.opts.format == Format::Json {
            if self.rows > 0 {
                self.out.write_all(b"\n")?;
            }
            self.out.write_all(b"]\n")?;
        }
        self.out.flush()?;
        Ok(())
    }
}

/// Formats an in-memory selection (clipboard copy).
pub fn format_rows(opts: FormatOptions, columns: &[ColumnMeta], rows: &[Vec<Value>]) -> Result<String> {
    let mut w = FormatWriter::new(Vec::new(), opts);
    w.columns(columns)?;
    for r in rows {
        w.row(r)?;
    }
    w.finish()?;
    let mut s = String::from_utf8(w.into_inner()).map_err(|e| crate::error::Error::Io(e.to_string()))?;
    // Clipboard text should not end with a newline for single values.
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Vec<ColumnMeta> {
        vec![
            ColumnMeta {
                name: "id".into(),
                type_name: "int4".into(),
                kind: ValueKind::Number,
                source: None,
            },
            ColumnMeta {
                name: "name".into(),
                type_name: "text".into(),
                kind: ValueKind::Text,
                source: None,
            },
            ColumnMeta {
                name: "ok".into(),
                type_name: "bool".into(),
                kind: ValueKind::Bool,
                source: None,
            },
            ColumnMeta {
                name: "doc".into(),
                type_name: "jsonb".into(),
                kind: ValueKind::Json,
                source: None,
            },
        ]
    }

    fn rows() -> Vec<Vec<Value>> {
        vec![
            vec![
                Some("1".into()),
                Some("a,b \"q\"".into()),
                Some("t".into()),
                Some("{\"k\": [1, 2]}".into()),
            ],
            vec![Some("2".into()), None, Some("false".into()), None],
        ]
    }

    fn fmt(format: Format, header: bool) -> String {
        let opts = FormatOptions {
            format,
            header,
            table: Some("\"public\".\"t\"".into()),
            dialect: Dialect::Postgres,
        };
        format_rows(opts, &cols(), &rows()).unwrap()
    }

    #[test]
    fn csv_and_tsv() {
        assert_eq!(
            fmt(Format::Csv, true),
            "id,name,ok,doc\n1,\"a,b \"\"q\"\"\",t,\"{\"\"k\"\": [1, 2]}\"\n2,,false,"
        );
        assert_eq!(
            fmt(Format::Tsv, false),
            "1\t\"a,b \"\"q\"\"\"\tt\t\"{\"\"k\"\": [1, 2]}\"\n2\t\tfalse\t"
        );
    }

    #[test]
    fn json_types() {
        assert_eq!(
            fmt(Format::Json, true),
            "[\n  {\"id\": 1, \"name\": \"a,b \\\"q\\\"\", \"ok\": true, \"doc\": {\"k\":[1,2]}},\n  {\"id\": 2, \"name\": null, \"ok\": false, \"doc\": null}\n]"
        );
        let empty = format_rows(
            FormatOptions {
                format: Format::Json,
                header: true,
                table: None,
                dialect: Dialect::Mysql,
            },
            &cols(),
            &[],
        )
        .unwrap();
        assert_eq!(empty, "[]");
    }

    #[test]
    fn sql_inserts() {
        assert_eq!(
            fmt(Format::Sql, true),
            "INSERT INTO \"public\".\"t\" (\"id\", \"name\", \"ok\", \"doc\") VALUES (1, 'a,b \"q\"', 't', '{\"k\": [1, 2]}');\nINSERT INTO \"public\".\"t\" (\"id\", \"name\", \"ok\", \"doc\") VALUES (2, NULL, 'false', NULL);"
        );
    }

    #[test]
    fn markdown_escapes_pipes_and_newlines() {
        let opts = FormatOptions {
            format: Format::Markdown,
            header: true,
            table: None,
            dialect: Dialect::Postgres,
        };
        let out = format_rows(opts, &cols()[..2], &[vec![Some("7".into()), Some("a|b\nc".into())]]).unwrap();
        assert_eq!(out, "| id | name |\n| ---: | --- |\n| 7 | a\\|b<br>c |");
    }

    #[test]
    fn json_number_grammar() {
        for ok in ["0", "-1", "3.14", "1e10", "-0.5E-3"] {
            assert!(is_json_number(ok), "{ok}");
        }
        for bad in ["", "-", "01", "1.", ".5", "NaN", "Infinity", "1e", "+1", "1_000"] {
            assert!(!is_json_number(bad), "{bad}");
        }
    }
}
