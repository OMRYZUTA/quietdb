use serde::{Deserialize, Serialize};

/// SQL dialect: quoting and lexical rules. Engines that speak the PostgreSQL
/// wire protocol (PostgreSQL, CockroachDB) share one dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dialect {
    Postgres,
    Mysql,
}

impl Dialect {
    pub fn quote_ident(self, ident: &str) -> String {
        match self {
            Dialect::Postgres => format!("\"{}\"", ident.replace('"', "\"\"")),
            Dialect::Mysql => format!("`{}`", ident.replace('`', "``")),
        }
    }

    /// `schema.table`, both parts quoted. An empty schema yields just the table.
    pub fn qualify(self, schema: &str, table: &str) -> String {
        if schema.is_empty() {
            self.quote_ident(table)
        } else {
            format!("{}.{}", self.quote_ident(schema), self.quote_ident(table))
        }
    }

    /// A string literal that the server coerces to the column type on insert,
    /// update and comparison.
    pub fn quote_literal(self, value: &str) -> String {
        match self {
            // standard_conforming_strings is on by default since PostgreSQL 9.1
            // and always on in CockroachDB, so only quotes need doubling.
            // NUL cannot appear in PostgreSQL text at all.
            Dialect::Postgres => format!("'{}'", value.replace('\'', "''")),
            Dialect::Mysql => {
                let mut out = String::with_capacity(value.len() + 2);
                out.push('\'');
                for c in value.chars() {
                    match c {
                        '\'' => out.push_str("''"),
                        '\\' => out.push_str("\\\\"),
                        '\0' => out.push_str("\\0"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\u{1a}' => out.push_str("\\Z"),
                        c => out.push(c),
                    }
                }
                out.push('\'');
                out
            }
        }
    }

    pub fn literal_or_null(self, value: Option<&str>) -> String {
        match value {
            Some(v) => self.quote_literal(v),
            None => "NULL".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_identifiers() {
        assert_eq!(Dialect::Postgres.quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(Dialect::Mysql.quote_ident("a`b"), "`a``b`");
        assert_eq!(Dialect::Postgres.qualify("public", "t"), "\"public\".\"t\"");
        assert_eq!(Dialect::Mysql.qualify("", "t"), "`t`");
    }

    #[test]
    fn quotes_literals() {
        assert_eq!(Dialect::Postgres.quote_literal("it's \\ ok"), "'it''s \\ ok'");
        assert_eq!(Dialect::Mysql.quote_literal("it's \\ ok\n"), "'it''s \\\\ ok\\n'");
        assert_eq!(Dialect::Mysql.literal_or_null(None), "NULL");
    }
}
