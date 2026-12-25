//! Lexical helpers over raw SQL text: statement splitting, finding the
//! statement under the cursor, and classifying statements as reads or writes.
//! The lexer only knows enough to skip strings, quoted identifiers and
//! comments correctly for each dialect.

use serde::Serialize;

use crate::dialect::Dialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Span {
    /// Byte offsets into the source text.
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Word,
    Semicolon,
    Other,
}

/// Yields (token kind, start, end) for every token that is not whitespace,
/// a comment, or the inside of a string. Strings and quoted identifiers come
/// out as `Other`.
fn lex(sql: &str, dialect: Dialect) -> Vec<(Tok, usize, usize)> {
    let b = sql.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut out = Vec::new();
    while i < n {
        let c = b[i];
        // whitespace
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // line comments
        if c == b'-' && i + 1 < n && b[i + 1] == b'-' {
            if dialect == Dialect::Mysql && i + 2 < n && !b[i + 2].is_ascii_whitespace() {
                // MySQL needs whitespace after `--`; otherwise it is two minus signs.
                out.push((Tok::Other, i, i + 1));
                i += 1;
                continue;
            }
            while i < n && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'#' && dialect == Dialect::Mysql {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // block comments (nested in PostgreSQL)
        if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
            let mut depth = 1;
            i += 2;
            while i < n && depth > 0 {
                if b[i] == b'*' && i + 1 < n && b[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else if dialect == Dialect::Postgres && b[i] == b'/' && i + 1 < n && b[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if c == b';' {
            out.push((Tok::Semicolon, i, i + 1));
            i += 1;
            continue;
        }
        // strings and quoted identifiers
        if c == b'\'' || c == b'"' || (c == b'`' && dialect == Dialect::Mysql) {
            let start = i;
            let backslash = match dialect {
                Dialect::Mysql => c != b'`',
                Dialect::Postgres => c == b'\'' && start > 0 && (b[start - 1] == b'E' || b[start - 1] == b'e'),
            };
            i += 1;
            while i < n {
                if backslash && b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == c {
                    if i + 1 < n && b[i + 1] == c {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push((Tok::Other, start, i.min(n)));
            i = i.min(n);
            continue;
        }
        // dollar quoting: $tag$ ... $tag$
        if c == b'$' && dialect == Dialect::Postgres {
            let mut j = i + 1;
            while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let tag_is_param = j > i + 1 && b[i + 1].is_ascii_digit();
            if j < n && b[j] == b'$' && !tag_is_param {
                let tag = &sql[i..=j];
                let start = i;
                match sql[j + 1..].find(tag) {
                    Some(pos) => i = j + 1 + pos + tag.len(),
                    None => i = n,
                }
                out.push((Tok::Other, start, i));
                continue;
            }
        }
        if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 {
            let start = i;
            while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80) {
                i += 1;
            }
            // E'...' string prefix: let the string branch handle the quote.
            out.push((Tok::Word, start, i));
            continue;
        }
        out.push((Tok::Other, i, i + 1));
        i += 1;
    }
    out
}

/// Splits a script into statements. Each span covers the statement text from
/// its first token to its last token, excluding the terminating semicolon.
pub fn split(sql: &str, dialect: Dialect) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut cur: Option<Span> = None;
    for (tok, s, e) in lex(sql, dialect) {
        match tok {
            Tok::Semicolon => {
                if let Some(span) = cur.take() {
                    spans.push(span);
                }
            }
            _ => match cur.as_mut() {
                Some(span) => span.end = e,
                None => cur = Some(Span { start: s, end: e }),
            },
        }
    }
    if let Some(span) = cur {
        spans.push(span);
    }
    spans
}

/// The statement the cursor is in. A cursor on the whitespace or comment
/// after a statement belongs to that statement; before the first statement it
/// belongs to the first.
pub fn statement_at(sql: &str, dialect: Dialect, cursor: usize) -> Option<Span> {
    let spans = split(sql, dialect);
    let mut best: Option<Span> = None;
    for span in &spans {
        if span.start <= cursor {
            best = Some(*span);
        } else {
            break;
        }
    }
    // The statement before the cursor wins, unless a blank line separates the
    // cursor from it and the next statement follows without one.
    if let Some(prev) = best {
        if cursor <= prev.end {
            return Some(prev);
        }
        let gap = &sql[prev.end.min(sql.len())..cursor.min(sql.len())];
        let blank_lines = gap.matches('\n').count() >= 2;
        if blank_lines && let Some(next) = spans.iter().find(|s| s.start > cursor) {
            let gap_next = &sql[cursor.min(sql.len())..next.start];
            if !gap_next.contains("\n\n") {
                return Some(*next);
            }
        }
        return Some(prev);
    }
    spans.first().copied()
}

fn words(sql: &str, dialect: Dialect) -> Vec<String> {
    lex(sql, dialect)
        .into_iter()
        .filter(|(t, _, _)| *t == Tok::Word)
        .map(|(_, s, e)| sql[s..e].to_ascii_uppercase())
        .collect()
}

/// The first keyword of a statement, upper-cased, ignoring comments and
/// leading parentheses.
pub fn leading_keyword(sql: &str, dialect: Dialect) -> Option<String> {
    words(sql, dialect).into_iter().next()
}

const WRITE_KEYWORDS: &[&str] = &[
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
    "UPSERT",
    "REPLACE",
    "CREATE",
    "DROP",
    "ALTER",
    "TRUNCATE",
    "GRANT",
    "REVOKE",
    "COPY",
    "RENAME",
    "COMMENT",
    "REINDEX",
    "VACUUM",
    "CLUSTER",
    "LOAD",
    "CALL",
    "DO",
    "IMPORT",
    "REFRESH",
    "LOCK",
    "SECURITY",
    "REASSIGN",
    "IMPORT",
    "OPTIMIZE",
    "REPAIR",
    "HANDLER",
    "INSTALL",
    "UNINSTALL",
];

const DML_KEYWORDS: &[&str] = &["INSERT", "UPDATE", "DELETE", "MERGE", "UPSERT", "REPLACE"];

/// True when the statement may modify data or schema. Used to refuse writes on
/// read-only connections before they reach the server (which also enforces
/// read-only at the session level).
pub fn is_write(sql: &str, dialect: Dialect) -> bool {
    let ws = words(sql, dialect);
    let Some(first) = ws.first() else {
        return false;
    };
    if WRITE_KEYWORDS.contains(&first.as_str()) {
        return true;
    }
    match first.as_str() {
        // CTEs can wrap data-modifying statements.
        "WITH" => ws.iter().any(|w| DML_KEYWORDS.contains(&w.as_str())),
        // EXPLAIN ANALYZE executes the statement.
        "EXPLAIN" => {
            ws.iter().any(|w| w == "ANALYZE" || w == "ANALYSE")
                && ws.iter().skip(1).any(|w| WRITE_KEYWORDS.contains(&w.as_str()))
        }
        // SELECT ... INTO creates a table in PostgreSQL / writes a file in MySQL.
        "SELECT" => ws.iter().any(|w| w == "INTO"),
        _ => false,
    }
}

/// True when the statement only reads and may be cancelled once enough rows
/// have been fetched without undoing anything.
pub fn is_pure_read(sql: &str, dialect: Dialect) -> bool {
    let ws = words(sql, dialect);
    let Some(first) = ws.first() else {
        return false;
    };
    match first.as_str() {
        "SELECT" | "VALUES" | "TABLE" | "SHOW" | "DESCRIBE" | "DESC" => !is_write(sql, dialect),
        "WITH" => !is_write(sql, dialect),
        "EXPLAIN" => !ws.iter().any(|w| w == "ANALYZE" || w == "ANALYSE"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str, d: Dialect) -> Vec<&str> {
        split(sql, d).into_iter().map(|s| &sql[s.start..s.end]).collect()
    }

    #[test]
    fn splits_simple_statements() {
        assert_eq!(
            texts("select 1; select 2 ;\n\n select 3", Dialect::Postgres),
            vec!["select 1", "select 2", "select 3"]
        );
        assert_eq!(texts(";;  ;", Dialect::Postgres), Vec::<&str>::new());
    }

    #[test]
    fn ignores_semicolons_in_strings_and_comments() {
        let sql = "select ';' as a, \"x;y\" -- c;\n from t; /* a; /* nested; */ b; */ select 2";
        assert_eq!(
            texts(sql, Dialect::Postgres),
            vec!["select ';' as a, \"x;y\" -- c;\n from t", "select 2"]
        );
        let my = "select 'it\\'s;' , `a;b` # c;\n; select \"q;\"";
        assert_eq!(
            texts(my, Dialect::Mysql),
            vec!["select 'it\\'s;' , `a;b`", "select \"q;\""]
        );
    }

    #[test]
    fn handles_dollar_quotes_and_escape_strings() {
        let sql =
            "create function f() returns int as $body$ select 1; $body$ language sql; select E'a\\';b'; select $1";
        assert_eq!(
            texts(sql, Dialect::Postgres),
            vec![
                "create function f() returns int as $body$ select 1; $body$ language sql",
                "select E'a\\';b'",
                "select $1"
            ]
        );
    }

    #[test]
    fn mysql_double_dash_needs_space() {
        assert_eq!(
            texts("select 1--1; select 2", Dialect::Mysql),
            vec!["select 1--1", "select 2"]
        );
    }

    #[test]
    fn finds_statement_under_cursor() {
        let sql = "select 1;\nselect 2;\n\n\nselect 3";
        let at = |c| statement_at(sql, Dialect::Postgres, c).map(|s| &sql[s.start..s.end]);
        assert_eq!(at(0), Some("select 1"));
        assert_eq!(at(9), Some("select 1")); // right after the semicolon
        assert_eq!(at(12), Some("select 2"));
        assert_eq!(at(20), Some("select 2")); // line right after the statement
        assert_eq!(at(21), Some("select 3")); // past a blank line, next statement
        assert_eq!(at(sql.len()), Some("select 3"));
        assert_eq!(statement_at("  ", Dialect::Postgres, 1), None);
    }

    #[test]
    fn classifies_reads_and_writes() {
        let d = Dialect::Postgres;
        assert!(is_write("insert into t values (1)", d));
        assert!(is_write("/* x */ UPDATE t set a=1", d));
        assert!(is_write("with x as (delete from t returning *) select * from x", d));
        assert!(is_write("select * into t2 from t", d));
        assert!(!is_write("select 'insert' from t", d));
        assert!(!is_write("set search_path = x", d));
        assert!(is_pure_read("(select 1)", d));
        assert!(is_pure_read("with a as (select 1) select * from a", d));
        assert!(!is_pure_read("explain analyze select 1", d));
        assert!(!is_pure_read("insert into t select 1 returning *", d));
        assert_eq!(leading_keyword("  -- hi\n (select 1)", d).as_deref(), Some("SELECT"));
    }
}
