//! The Ask tab's AI side: builds the prompt from the open database's names, the
//! shop note and the question, calls Claude through the Claude Code
//! sign-in on this Mac, and checks the structured answer.
//!
//! Only names (and, when the caller allows it, a few short sample values) leave
//! the machine; the generated SQL is never run here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::dialect::Dialect;
use crate::driver::CancelFlag;
use crate::error::{Error, Result};
use crate::model::{CatalogEntry, TableKind};

pub const MODEL: &str = "claude-opus-5-5";

/// The note that ships with the app; copied to the data folder on first use.
pub const DEFAULT_NOTE: &str = include_str!("../../../context/shop.md");

/// Statement time limit of the Ask tab's own database session.
pub const ASK_TIMEOUT_MS: u64 = 30_000;

/// How long one call to Claude may take before it is stopped.
const CLAUDE_TIMEOUT: Duration = Duration::from_secs(180);

/// Past this many characters of schema text, remaining tables are left out.
const MAX_SCHEMA_CHARS: usize = 400_000;

/// The statement that makes an Ask session stop long queries. Read-only mode
/// itself comes from the driver (`ConnectionConfig::read_only`).
pub fn timeout_statement(dialect: Dialect) -> String {
    match dialect {
        Dialect::Postgres => format!("SET statement_timeout = {ASK_TIMEOUT_MS}"),
        Dialect::Mysql => format!("SET SESSION MAX_EXECUTION_TIME = {ASK_TIMEOUT_MS}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartKind {
    Bar,
    Line,
    Number,
    Table,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Chart {
    #[serde(rename = "type")]
    pub kind: ChartKind,
    #[serde(default)]
    pub x: String,
    #[serde(default)]
    pub y: Vec<String>,
    #[serde(default)]
    pub title: String,
}

/// What the person's input turned out to be.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AnswerKind {
    /// Plain words: `query` and `aggregation` answer them.
    #[default]
    Question,
    /// A SQL query with a mistake: `query` is the corrected statement,
    /// `explanation` says what was wrong, and `aggregation` is empty.
    Fix,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Answer {
    #[serde(default)]
    pub kind: AnswerKind,
    /// False when the open database has no tables that could answer the
    /// question; then `query` and `aggregation` are empty.
    #[serde(default = "yes")]
    pub answerable: bool,
    /// What was looked for and not found (only when not answerable).
    #[serde(default)]
    pub missing: String,
    /// Which connection or database would hold it (only when not answerable).
    #[serde(default)]
    pub where_to_look: String,
    pub explanation: String,
    pub query: String,
    pub aggregation: String,
    pub chart: Chart,
}

fn yes() -> bool {
    true
}

/// JSON Schema of [`Answer`], passed to Claude for structured output.
pub fn answer_schema() -> Json {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["question", "fix"], "description": "fix only when the input is a SQL query with a mistake and you return its corrected form; question otherwise." },
            "answerable": { "type": "boolean", "description": "False when no table of the connected database can answer the question." },
            "missing": { "type": "string", "description": "Only when answerable is false: one short line naming the tables or entities the question needs that the schema lacks (no more than 20 words). Otherwise empty." },
            "where_to_look": { "type": "string", "description": "Only when answerable is false: one short line naming the database and the connection from the list that would hold them, or saying no listed connection does (no more than 20 words). Otherwise empty." },
            "explanation": { "type": "string", "description": "One or two sentences: what the queries do and any assumption made." },
            "query": { "type": "string", "description": "One SQL statement that answers the question with the matching rows." },
            "aggregation": { "type": "string", "description": "One SQL statement that aggregates the same data into few rows suited to a chart." },
            "chart": {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "enum": ["bar", "line", "number", "table"] },
                    "x": { "type": "string", "description": "Aggregation column on the x axis (the category or the time); empty for number and table." },
                    "y": { "type": "array", "items": { "type": "string" }, "description": "Numeric aggregation columns to plot." },
                    "title": { "type": "string" }
                },
                "required": ["type", "x", "y", "title"],
                "additionalProperties": false
            }
        },
        "required": ["kind", "answerable", "missing", "where_to_look", "explanation", "query", "aggregation", "chart"],
        "additionalProperties": false
    })
}

const SYSTEM_PROMPT: &str = "You turn a person's question about a database into SQL for a database client. \
You are given the database engine and version, the tables with their columns, optionally sample values of some columns, \
and a short note about the entities the team owns. Rules: \
Write SQL in the dialect of the given engine. CockroachDB speaks PostgreSQL SQL. \
Use only tables and columns that appear in the schema; qualify tables with their schema. \
Both statements must only read: one SELECT (or WITH ... SELECT) each, no semicolons inside, no writes. \
Keep the first query to the rows the person asked for and add a LIMIT of at most 500. \
The aggregation summarises the same data into few rows (at most about 50) with one category or time column and numeric columns; \
alias every computed column with a plain name. \
Choose the chart: line for a time series, bar for a comparison between categories, number for a single value, table when no chart fits. \
Chart x and y must be column names of the aggregation. \
Use sample values to spell filters exactly; never invent a value you were not shown or told about. \
Before writing SQL, check that the schema has the tables the question is about. \
If it does not (for example it asks about Partner accounts and no table looks like one), do not answer a different question and do not write placeholder queries: \
set answerable to false, leave query and aggregation empty, say in missing what the question needs and the schema lacks, \
and say in where_to_look which database from the team note and which connection from the connection list would hold it (or that none of them is known). \
If the question is ambiguous, pick the most likely meaning and say so in the explanation. \
If a previous query is supplied, the person edited it: keep their changes and apply the new question to it. \
If the input section says the text looks like SQL and failed to run, decide what it is. \
When it is a SQL query with a mistake (a typo, a wrong or misspelled table or column name, a missing keyword or quote), set kind to fix, put the corrected statement in query \
(change as little as possible, keep it one read-only statement), leave aggregation empty, set chart type to table, and say in explanation what was wrong and what you changed. \
When it is really a question in plain words that happens to start with a SQL word, set kind to question and answer it as usual.";

/// Everything the prompt is built from.
pub struct PromptInput<'a> {
    pub engine: &'a str,
    pub version: &'a str,
    pub database: &'a str,
    pub catalog: &'a [CatalogEntry],
    /// (`schema.table`, column) to a few sample values.
    pub samples: &'a HashMap<(String, String), Vec<String>>,
    pub note: &'a str,
    /// The app's saved connections, one `name: engine, database` line each.
    pub connections: &'a [String],
    pub question: &'a str,
    /// Set when the question text looks like SQL and running it failed: the error.
    pub failed_with: Option<&'a str>,
    pub current_query: Option<&'a str>,
    pub current_aggregation: Option<&'a str>,
}

/// One line per table: `schema.table(col type, col type, ...)`.
pub fn render_schema(catalog: &[CatalogEntry], samples: &HashMap<(String, String), Vec<String>>) -> (String, usize) {
    let mut out = String::new();
    let mut shown = 0;
    for e in catalog {
        let full = format!("{}.{}", e.schema, e.table);
        let cols: Vec<String> = e
            .columns
            .iter()
            .map(|c| match samples.get(&(full.clone(), c.name.clone())) {
                Some(v) if !v.is_empty() => {
                    format!("{} {} [e.g. {}]", c.name, c.type_name, v.join(" | "))
                }
                _ => format!("{} {}", c.name, c.type_name),
            })
            .collect();
        let kind = if e.kind == TableKind::View { "view " } else { "" };
        let line = format!("{kind}{full}({})\n", cols.join(", "));
        if out.len() + line.len() > MAX_SCHEMA_CHARS {
            break;
        }
        out.push_str(&line);
        shown += 1;
    }
    if shown < catalog.len() {
        out.push_str(&format!(
            "... {} more tables left out for size\n",
            catalog.len() - shown
        ));
    }
    (out, shown)
}

pub fn build_prompt(p: &PromptInput) -> String {
    let (schema, _) = render_schema(p.catalog, p.samples);
    let mut s = String::new();
    s.push_str(&format!(
        "Engine: {}\nServer version: {}\nDatabase: {}\n\n",
        p.engine,
        p.version.trim(),
        p.database
    ));
    s.push_str("## Tables\n");
    s.push_str(&schema);
    s.push_str("\n## Team note\n");
    s.push_str(p.note.trim());
    s.push('\n');
    if !p.connections.is_empty() {
        s.push_str("\n## Connections in the app (the open one is the database above)\n");
        for c in p.connections {
            s.push_str(&format!("- {c}\n"));
        }
    }
    if let Some(q) = p.current_query.filter(|q| !q.trim().is_empty()) {
        s.push_str(&format!("\n## Person's current query (edited by them)\n{}\n", q.trim()));
    }
    if let Some(q) = p.current_aggregation.filter(|q| !q.trim().is_empty()) {
        s.push_str(&format!(
            "\n## Person's current aggregation (edited by them)\n{}\n",
            q.trim()
        ));
    }
    if let Some(err) = p.failed_with {
        s.push_str(&format!(
            "\n## Input that looks like SQL\nThe person typed the text below. Running it read-only failed with: {}\n",
            err.trim()
        ));
    }
    s.push_str(&format!("\n## Question\n{}\n", p.question.trim()));
    s
}

fn strip_fences(s: &str) -> &str {
    let t = s.trim();
    let t = t.strip_prefix("```json").or_else(|| t.strip_prefix("```")).unwrap_or(t);
    t.strip_suffix("```").unwrap_or(t).trim()
}

/// Reads the output of `claude -p --output-format json` and checks the answer.
pub fn parse_answer(stdout: &str) -> Result<Answer> {
    let env: Json = serde_json::from_str(stdout.trim())
        .map_err(|e| Error::invalid(format!("Claude returned something that is not JSON: {e}")))?;
    let text = |k: &str| env.get(k).and_then(Json::as_str).unwrap_or_default().to_string();
    if env.get("is_error").and_then(Json::as_bool) == Some(true) {
        let msg = text("result");
        return Err(Error::invalid(if msg.is_empty() {
            "Claude reported an error".to_string()
        } else {
            format!("Claude: {msg}")
        }));
    }
    let payload = match env.get("structured_output") {
        Some(v) if v.is_object() => v.clone(),
        _ => {
            let result = text("result");
            if result.trim().is_empty() {
                return Err(Error::invalid(
                    "Claude answered with nothing (it may have declined the question)",
                ));
            }
            serde_json::from_str(strip_fences(&result)).map_err(|_| {
                Error::invalid(format!(
                    "Claude did not return the expected answer: {}",
                    result.chars().take(300).collect::<String>()
                ))
            })?
        }
    };
    let answer: Answer = serde_json::from_value(payload)
        .map_err(|e| Error::invalid(format!("Claude's answer is missing a part: {e}")))?;
    if !answer.answerable {
        if answer.missing.trim().is_empty() {
            return Err(Error::invalid("Claude said it cannot answer but not what is missing"));
        }
        return Ok(Answer {
            query: String::new(),
            aggregation: String::new(),
            ..answer
        });
    }
    if answer.kind == AnswerKind::Fix {
        if answer.query.trim().is_empty() {
            return Err(Error::invalid("Claude suggested a fix but returned no query"));
        }
        return Ok(Answer {
            aggregation: String::new(),
            ..answer
        });
    }
    if answer.query.trim().is_empty() || answer.aggregation.trim().is_empty() {
        return Err(Error::invalid("Claude's answer has an empty query or aggregation"));
    }
    Ok(answer)
}

/// Where the `claude` program lives. A desktop app started from Finder has a
/// minimal search path, so well-known install places are tried explicitly.
pub fn find_claude() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("QUIETDB_CLAUDE_BIN") {
        return Some(PathBuf::from(p));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(h) = &home {
        candidates.push(h.join(".local/bin/claude"));
        candidates.push(h.join(".claude/local/claude"));
    }
    candidates.push("/opt/homebrew/bin/claude".into());
    candidates.push("/usr/local/bin/claude".into());
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join("claude")));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Runs Claude once and returns its raw JSON output. The child is killed when
/// `cancel` is set or the time limit passes.
pub async fn run_claude(bin: &Path, workdir: &Path, prompt: &str, cancel: &CancelFlag) -> Result<String> {
    std::fs::create_dir_all(workdir)?;
    let mut cmd = Command::new(bin);
    cmd.args([
        "-p",
        "--model",
        MODEL,
        "--output-format",
        "json",
        "--tools",
        "",
        "--strict-mcp-config",
        "--no-session-persistence",
        "--system-prompt",
        SYSTEM_PROMPT,
        "--json-schema",
    ])
    .arg(answer_schema().to_string())
    // The sign-in is the point: never fall back to a billed API key.
    .env_remove("ANTHROPIC_API_KEY")
    .env_remove("ANTHROPIC_AUTH_TOKEN")
    .current_dir(workdir)
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Io(format!("Could not start Claude Code ({}): {e}", bin.display())))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let input = prompt.as_bytes().to_vec();
    // Written on its own task so a large prompt cannot deadlock against output.
    tokio::spawn(async move {
        let _ = stdin.write_all(&input).await;
        let _ = stdin.shutdown().await;
    });
    let wait = child.wait_with_output();
    tokio::pin!(wait);
    let deadline = tokio::time::sleep(CLAUDE_TIMEOUT);
    tokio::pin!(deadline);
    let output = loop {
        tokio::select! {
            out = &mut wait => break out?,
            _ = &mut deadline => return Err(Error::Io("Claude took longer than 3 minutes and was stopped".into())),
            _ = tokio::time::sleep(Duration::from_millis(100)) => cancel.check()?,
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    if !output.status.success() && stdout.trim().is_empty() {
        let err = String::from_utf8_lossy(&output.stderr);
        let hint = if err.to_lowercase().contains("login") || err.to_lowercase().contains("auth") {
            " Sign in with `claude` in a terminal first."
        } else {
            ""
        };
        return Err(Error::Io(format!(
            "Claude Code failed: {}{hint}",
            err.trim().chars().take(400).collect::<String>()
        )));
    }
    Ok(stdout)
}

const SENSITIVE_HINTS: &[&str] = &[
    "email",
    "mail",
    "phone",
    "password",
    "passwd",
    "secret",
    "token",
    "key",
    "address",
    "ssn",
    "iban",
    "card",
    "name",
    "salt",
    "hash",
    "credential",
    "auth",
    "birth",
    "tax",
];

/// Whether a column's sample values may be sent: short text only, and never
/// anything whose name suggests personal data or credentials. Shop-level
/// names such as `platform` or `status` pass; `name` does not.
pub fn sample_worthy(column: &str, type_name: &str) -> bool {
    let t = type_name.to_lowercase();
    let texty = t.contains("char") || t.contains("text") || t.contains("string") || t.contains("enum");
    let c = column.to_lowercase();
    texty && !SENSITIVE_HINTS.iter().any(|h| c.contains(h))
}

/// The query that fetches a few short, frequent values of one column from a
/// bounded slice of the table.
pub fn sample_query(dialect: Dialect, schema: &str, table: &str, column: &str) -> String {
    let t = dialect.qualify(schema, table);
    let c = dialect.quote_ident(column);
    let len = match dialect {
        Dialect::Postgres => format!("length(CAST({c} AS TEXT))"),
        Dialect::Mysql => format!("CHAR_LENGTH(CAST({c} AS CHAR))"),
    };
    format!(
        "SELECT {c} FROM (SELECT {c} FROM {t} WHERE {c} IS NOT NULL AND {len} <= 40 LIMIT 200) s \
         GROUP BY {c} ORDER BY count(*) DESC LIMIT 5"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CatalogColumn;

    fn entry(schema: &str, table: &str, cols: &[(&str, &str)]) -> CatalogEntry {
        CatalogEntry {
            schema: schema.into(),
            table: table.into(),
            kind: TableKind::Table,
            columns: cols
                .iter()
                .map(|(n, t)| CatalogColumn {
                    name: (*n).into(),
                    type_name: (*t).into(),
                })
                .collect(),
        }
    }

    fn shops() -> Vec<CatalogEntry> {
        vec![
            entry(
                "public",
                "shops",
                &[
                    ("id", "bigint"),
                    ("shop_url", "text"),
                    ("platform", "text"),
                    ("status", "text"),
                    ("live_at", "timestamp without time zone"),
                ],
            ),
            entry(
                "public",
                "product_configs",
                &[("shop_url", "text"), ("config_type", "text")],
            ),
        ]
    }

    #[test]
    fn schema_lists_one_line_per_table_with_samples() {
        let mut samples = HashMap::new();
        samples.insert(
            ("public.shops".to_string(), "platform".to_string()),
            vec!["shopify".to_string(), "magento".to_string()],
        );
        let (text, shown) = render_schema(&shops(), &samples);
        assert_eq!(shown, 2);
        assert_eq!(
            text,
            "public.shops(id bigint, shop_url text, platform text [e.g. shopify | magento], status text, live_at timestamp without time zone)\n\
             public.product_configs(shop_url text, config_type text)\n"
        );
    }

    #[test]
    fn prompt_carries_engine_note_question_and_edited_query() {
        let samples = HashMap::new();
        let cat = shops();
        let p = PromptInput {
            engine: "CockroachDB",
            version: "CockroachDB CCL v24.3.1 (x86_64-pc-linux-gnu)\n",
            database: "shop_db",
            catalog: &cat,
            samples: &samples,
            note: "shops is a copy of demo_app.shops.\n",
            connections: &["Shop prod: PostgreSQL, database shop_db".to_string()],
            question: "How many shops went live last month?",
            failed_with: None,
            current_query: Some("SELECT 1"),
            current_aggregation: None,
        };
        let s = build_prompt(&p);
        assert!(s.starts_with(
            "Engine: CockroachDB\nServer version: CockroachDB CCL v24.3.1 (x86_64-pc-linux-gnu)\nDatabase: shop_db\n"
        ));
        assert!(s.contains("## Team note\nshops is a copy of demo_app.shops.\n"));
        assert!(s.contains("## Connections in the app (the open one is the database above)\n- Shop prod: PostgreSQL, database shop_db\n"));
        assert!(s.contains("## Person's current query (edited by them)\nSELECT 1\n"));
        assert!(!s.contains("current aggregation"));
        assert!(s.ends_with("## Question\nHow many shops went live last month?\n"));
    }

    #[test]
    fn oversized_schema_is_cut_and_says_so() {
        let wide: Vec<(String, String)> = (0..2000)
            .map(|i| (format!("column_number_{i}"), "text".into()))
            .collect();
        let cols: Vec<(&str, &str)> = wide.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let cat: Vec<CatalogEntry> = (0..40).map(|i| entry("public", &format!("t{i}"), &cols)).collect();
        let (text, shown) = render_schema(&cat, &HashMap::new());
        assert!(shown < 40 && shown > 0);
        assert!(text.ends_with(&format!("... {} more tables left out for size\n", 40 - shown)));
        assert!(text.len() < MAX_SCHEMA_CHARS + 100);
    }

    /// Shape of `claude -p --output-format json --json-schema ...` output.
    fn envelope(structured: Json) -> String {
        json!({
            "type": "result", "subtype": "success", "is_error": false,
            "result": "", "structured_output": structured
        })
        .to_string()
    }

    fn good() -> Json {
        json!({
            "answerable": true, "missing": "", "where_to_look": "",
            "explanation": "Counts shops by platform that went live last month.",
            "query": "SELECT shop_url, platform, live_at FROM public.shops WHERE live_at >= now() - interval '1 month' LIMIT 500",
            "aggregation": "SELECT platform, count(*) AS shops FROM public.shops WHERE live_at >= now() - interval '1 month' GROUP BY platform ORDER BY shops DESC",
            "chart": { "type": "bar", "x": "platform", "y": ["shops"], "title": "Shops live last month, by platform" }
        })
    }

    #[test]
    fn parses_structured_output() {
        let a = parse_answer(&envelope(good())).unwrap();
        assert_eq!(a.chart.kind, ChartKind::Bar);
        assert_eq!(a.chart.x, "platform");
        assert_eq!(a.chart.y, vec!["shops"]);
        assert!(a.aggregation.starts_with("SELECT platform, count(*)"));
    }

    #[test]
    fn falls_back_to_json_in_the_result_text() {
        let wrapped = json!({ "is_error": false, "result": format!("```json\n{}\n```", good()) }).to_string();
        assert_eq!(parse_answer(&wrapped).unwrap().chart.kind, ChartKind::Bar);
    }

    #[test]
    fn reports_claude_errors_and_empty_answers() {
        let err = json!({ "is_error": true, "result": "Not logged in" }).to_string();
        assert_eq!(parse_answer(&err).unwrap_err().to_string(), "Claude: Not logged in");
        let empty = json!({ "is_error": false, "result": "" }).to_string();
        assert!(parse_answer(&empty).unwrap_err().to_string().contains("declined"));
        assert!(parse_answer("not json").unwrap_err().to_string().contains("not JSON"));
    }

    /// Intent (captain feedback): a question the open database cannot answer
    /// must come back as "cannot answer" naming what is missing, never as SQL
    /// about something else.
    #[test]
    fn an_unanswerable_question_keeps_its_reason_and_drops_the_sql() {
        let mut a = good();
        a["answerable"] = json!(false);
        a["missing"] = json!("Partner accounts and the shops linked to them");
        a["where_to_look"] = json!("shop_db: connection Shop prod");
        let parsed = parse_answer(&envelope(a)).unwrap();
        assert!(!parsed.answerable);
        assert_eq!(parsed.missing, "Partner accounts and the shops linked to them");
        assert!(parsed.where_to_look.contains("Shop prod"));
        assert_eq!((parsed.query.as_str(), parsed.aggregation.as_str()), ("", ""));

        let mut vague = good();
        vague["answerable"] = json!(false);
        assert!(
            parse_answer(&envelope(vague))
                .unwrap_err()
                .to_string()
                .contains("not what is missing")
        );
    }

    #[test]
    fn a_fix_keeps_the_corrected_query_and_drops_the_aggregation() {
        let mut a = good();
        a["kind"] = json!("fix");
        a["query"] = json!("SELECT status, count(*) FROM shop.orders GROUP BY status");
        a["aggregation"] = json!("SELECT 1");
        let parsed = parse_answer(&envelope(a.clone())).unwrap();
        assert_eq!(parsed.kind, AnswerKind::Fix);
        assert!(parsed.query.contains("shop.orders") && parsed.aggregation.is_empty());
        a["query"] = json!(" ");
        assert!(parse_answer(&envelope(a)).unwrap_err().to_string().contains("no query"));
    }

    #[test]
    fn the_failed_run_error_reaches_the_prompt() {
        let catalog = [];
        let samples = HashMap::new();
        let p = build_prompt(&PromptInput {
            engine: "PostgreSQL",
            version: "16",
            database: "app",
            catalog: &catalog,
            samples: &samples,
            note: "",
            connections: &[],
            question: "SELEC 1",
            failed_with: Some("syntax error at or near \"SELEC\""),
            current_query: None,
            current_aggregation: None,
        });
        assert!(p.contains("failed with: syntax error at or near \"SELEC\""));
    }

    #[test]
    fn rules_tell_claude_to_decline_instead_of_guessing() {
        assert!(SYSTEM_PROMPT.contains("set answerable to false"));
        assert!(SYSTEM_PROMPT.contains("do not answer a different question"));
    }

    #[test]
    fn rejects_malformed_answers() {
        let mut missing = good();
        missing.as_object_mut().unwrap().remove("chart");
        assert!(
            parse_answer(&envelope(missing))
                .unwrap_err()
                .to_string()
                .contains("missing a part")
        );
        let mut bad_type = good();
        bad_type["chart"]["type"] = json!("pie");
        assert!(parse_answer(&envelope(bad_type)).is_err());
        let mut blank = good();
        blank["query"] = json!("  ");
        assert!(
            parse_answer(&envelope(blank))
                .unwrap_err()
                .to_string()
                .contains("empty")
        );
        let prose = json!({ "is_error": false, "result": "Sorry, I cannot help." }).to_string();
        assert!(
            parse_answer(&prose)
                .unwrap_err()
                .to_string()
                .contains("expected answer")
        );
    }

    #[test]
    fn schema_requires_every_answer_part() {
        let s = answer_schema();
        assert_eq!(
            s["required"],
            json!([
                "kind",
                "answerable",
                "missing",
                "where_to_look",
                "explanation",
                "query",
                "aggregation",
                "chart"
            ])
        );
        assert_eq!(
            s["properties"]["chart"]["properties"]["type"]["enum"],
            json!(["bar", "line", "number", "table"])
        );
    }

    #[test]
    fn samples_only_from_short_text_columns_without_personal_names() {
        assert!(sample_worthy("platform", "text"));
        assert!(sample_worthy("status", "character varying(32)"));
        assert!(sample_worthy("config_type", "varchar(64)"));
        assert!(!sample_worthy("id", "bigint"));
        assert!(!sample_worthy("live_at", "timestamp"));
        for c in ["name", "contact_email", "api_token", "billing_address", "phone"] {
            assert!(!sample_worthy(c, "text"), "{c}");
        }
    }

    #[test]
    fn sample_queries_are_bounded_and_quoted() {
        assert_eq!(
            sample_query(Dialect::Postgres, "public", "shops", "platform"),
            "SELECT \"platform\" FROM (SELECT \"platform\" FROM \"public\".\"shops\" WHERE \"platform\" IS NOT NULL AND length(CAST(\"platform\" AS TEXT)) <= 40 LIMIT 200) s GROUP BY \"platform\" ORDER BY count(*) DESC LIMIT 5"
        );
        assert!(
            sample_query(Dialect::Mysql, "shop", "orders", "status")
                .contains("CHAR_LENGTH(CAST(`status` AS CHAR)) <= 40 LIMIT 200")
        );
    }

    #[test]
    fn ask_session_timeout_is_thirty_seconds() {
        assert_eq!(timeout_statement(Dialect::Postgres), "SET statement_timeout = 30000");
        assert_eq!(
            timeout_statement(Dialect::Mysql),
            "SET SESSION MAX_EXECUTION_TIME = 30000"
        );
    }

    #[test]
    fn shipped_note_names_the_demo_schema_entities() {
        for t in [
            "customers",
            "products",
            "orders",
            "order_items",
            "audit_log",
            "vip_customers",
        ] {
            assert!(DEFAULT_NOTE.contains(t), "{t}");
        }
    }
}
