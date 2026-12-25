//! Diagnostics: a local log of what went wrong (and of connections opened or
//! lost), each entry with the stage it failed at, the cause in plain words,
//! a next step and timings; and the issue report the window's "Report issue"
//! button saves. Nothing here leaves the machine. Nothing written holds a
//! password, a token or a result row: errors and SQL go through [`redact`],
//! and results are only ever counted.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::history::HistoryEntry;
use crate::jsonl::JsonLines;
use crate::model::ConnectionConfig;

const LOG_KEEP: usize = 2000;
const MAX_ERROR_CHARS: usize = 2000;
const MAX_SQL_CHARS: usize = 1000;
const MASK: &str = "***";

// ---------------------------------------------------------------- causes

/// Where an action failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// Before the server was contacted: input checks, read-only rules, files.
    #[default]
    Check,
    /// Opening the connection: network, tunnel, TLS, sign-in.
    Connect,
    /// Running on an open connection.
    Run,
}

impl Stage {
    fn words(self) -> &'static str {
        match self {
            Stage::Check => "before contacting the server",
            Stage::Connect => "while connecting",
            Stage::Run => "while running",
        }
    }
}

/// Why something failed, in a form a person can act on.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// Stable code, such as `refused` or `sql_syntax`.
    pub code: String,
    /// The cause in plain words.
    pub cause: String,
    /// What to try next.
    pub hint: String,
    pub stage: Stage,
    /// The error as the window showed it, secrets masked, clipped.
    pub error: String,
}

impl Problem {
    pub fn new(e: &Error, stage: Stage, secrets: &[String]) -> Problem {
        let (code, cause, hint) = classify(e, stage);
        Problem {
            code: code.into(),
            cause: cause.into(),
            hint: hint.into(),
            stage,
            error: clip(&redact(&e.to_string(), secrets), MAX_ERROR_CHARS),
        }
    }
}

/// (code, cause, next step)
type Cause = (&'static str, &'static str, &'static str);

const CANCELLED: Cause = (
    "cancelled",
    "Cancelled",
    "The statement was stopped before it finished. Nothing is wrong with the connection.",
);
const READ_ONLY: Cause = (
    "read_only",
    "Blocked by a read-only connection",
    "Turn off read-only in the connection settings to write, or use a writable connection.",
);
const INVALID: Cause = ("invalid", "Invalid input", "Check the statement or the values entered.");
const NOT_FOUND: Cause = (
    "not_found",
    "Not found",
    "The connection or object no longer exists. Refresh the explorer.",
);
const KEYCHAIN: Cause = (
    "keychain",
    "Could not read the password from the Keychain",
    "Enter the password again in the connection settings. If macOS asks for Keychain access, choose Always Allow.",
);
const IO: Cause = (
    "io",
    "File or system error",
    "Check the file path and its permissions, or that the program named in the error is installed.",
);
const HOST_NOT_FOUND: Cause = (
    "host_not_found",
    "Host name not found",
    "The host name does not resolve. Check the host in the connection settings, and that any VPN or tunnel client is running.",
);
const REFUSED: Cause = (
    "refused",
    "Connection refused",
    "Nothing accepted the connection at this host and port. Check that the database, or the tunnel to it, is running and that the port is right.",
);
const CONNECT_TIMEOUT: Cause = (
    "connect_timeout",
    "Timed out connecting",
    "The server did not answer in time. Check the network, VPN or tunnel, and the host and port.",
);
const QUERY_TIMEOUT: Cause = (
    "query_timeout",
    "Query ran past its time limit",
    "Narrow the query (a WHERE clause or a LIMIT), or run it from a console, which has no time limit.",
);
const AUTH: Cause = (
    "auth",
    "User or password rejected",
    "Check the user name, and enter the password again in the connection settings.",
);
const NO_DATABASE: Cause = (
    "no_database",
    "Database not found",
    "The database named in the connection settings does not exist on this server. Check its name.",
);
const TLS: Cause = (
    "tls",
    "SSL/TLS problem",
    "Try another SSL mode in the connection settings: some servers need Require, others Disable.",
);
const CONNECTION_LOST: Cause = (
    "connection_lost",
    "Connection lost",
    "The connection dropped while in use. Check the network, VPN or tunnel, then run again.",
);
const PERMISSION: Cause = (
    "permission",
    "Permission denied",
    "The database user lacks the rights for this. Ask for access, or use another connection.",
);
const SQL_SYNTAX: Cause = (
    "sql_syntax",
    "SQL syntax error",
    "The server could not parse the statement. The error gives the position of the mistake.",
);
const MISSING_OBJECT: Cause = (
    "sql_missing_object",
    "Table or column not found",
    "A table, column or function in the statement does not exist here. Check the database and schema the tab uses.",
);
const CONNECT_FAILED: Cause = (
    "connect_failed",
    "Could not connect",
    "Check the host, port, user and SSL mode in the connection settings, and the network to the server.",
);
const SQL_ERROR: Cause = (
    "sql_error",
    "The server rejected the statement",
    "Read the server's message in the error.",
);

/// Errors that mean the connection itself is gone, so the session must be
/// rebuilt rather than reused.
pub fn is_connection_lost(e: &Error) -> bool {
    match e {
        Error::Db(m) => {
            let m = m.to_lowercase();
            m.contains("connection closed")
                || m.contains("connection reset")
                || m.contains("broken pipe")
                || m.contains("connectionclosed")
                || m.contains("connection was closed")
                || m.contains("io error")
                || m.contains("error communicating with the server")
        }
        _ => false,
    }
}

/// Names the cause of an error from its kind, its text (PostgreSQL,
/// CockroachDB and MySQL wording) and the stage it happened at.
pub fn classify(e: &Error, stage: Stage) -> Cause {
    match e {
        Error::Cancelled => return CANCELLED,
        Error::ReadOnly(_) => return READ_ONLY,
        Error::Keychain(_) => return KEYCHAIN,
        Error::Invalid(_) => return INVALID,
        Error::NotFound(_) => return NOT_FOUND,
        Error::Io(_) => return IO,
        Error::Db(_) => {}
    }
    let m = e.to_string().to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| m.contains(n));
    let connecting = stage == Stage::Connect || has(&["error connecting", "timed out connecting"]);
    if has(&[
        "failed to lookup address",
        "nodename nor servname",
        "name or service not known",
        "no such host",
        "name resolution",
        "could not translate host name",
    ]) {
        HOST_NOT_FOUND
    } else if has(&["connection refused"]) {
        REFUSED
    } else if has(&[
        "ran longer than",
        "statement timeout",
        "maximum statement execution time",
    ]) {
        QUERY_TIMEOUT
    } else if connecting && has(&["timed out", "timeout"]) {
        CONNECT_TIMEOUT
    } else if has(&[
        "password authentication failed",
        "authentication failed",
        "access denied for user",
        "no password supplied",
        "password is required",
        "[1045]",
    ]) {
        AUTH
    } else if has(&["unknown database", "[1049]"]) || (connecting && has(&["database"]) && has(&["does not exist"])) {
        NO_DATABASE
    } else if connecting && has(&["certificate", "tls", "ssl", "handshake"]) {
        TLS
    } else if is_connection_lost(e) || has(&["lost the connection"]) {
        CONNECTION_LOST
    } else if has(&["read-only transaction", "read only transaction", "[1792]"]) {
        READ_ONLY
    } else if has(&[
        "permission denied",
        "insufficient privilege",
        "command denied",
        "[1142]",
        "[1044]",
    ]) {
        PERMISSION
    } else if has(&["syntax error", "[1064]"]) {
        SQL_SYNTAX
    } else if has(&["unknown column", "doesn't exist", "[1054]", "[1146]"])
        || (has(&["does not exist"]) && has(&["relation", "column", "function", "schema", "table", "type "]))
    {
        MISSING_OBJECT
    } else if connecting {
        CONNECT_FAILED
    } else {
        SQL_ERROR
    }
}

// ---------------------------------------------------------------- masking

/// Words after which a value is a secret: `password=x`, `token: x`,
/// `PASSWORD 'x'`, `IDENTIFIED BY 'x'`, `Bearer x`.
const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "access_key",
    "identified by",
    "bearer",
];

/// Masks secrets in text: each known password, values after words that name
/// a secret, and the password part of URLs.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        // A password this short would also mask ordinary words.
        if s.chars().count() >= 4 {
            out = out.replace(s.as_str(), MASK);
        }
    }
    mask_url_passwords(&mask_secret_values(&out))
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_spaces(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    i
}

/// Index of the quote closing the literal opened at `open`; a doubled quote
/// is an escaped one.
fn closing_quote(b: &[u8], open: usize) -> usize {
    let q = b[open];
    let mut i = open + 1;
    while i < b.len() {
        if b[i] == q {
            if b.get(i + 1) == Some(&q) {
                i += 2;
                continue;
            }
            return i;
        }
        i += 1;
    }
    b.len()
}

// Every index this produces sits on an ASCII byte or the end of the text, so
// slicing the original text there never splits a character.
fn mask_secret_values(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        let at_word_start = i == 0 || !is_word(b[i - 1]);
        let word = SECRET_WORDS.iter().find(|w| {
            at_word_start && b[i..].starts_with(w.as_bytes()) && !b.get(i + w.len()).is_some_and(|c| is_word(*c))
        });
        let Some(word) = word else {
            i += 1;
            continue;
        };
        let after = i + word.len();
        let mut j = after;
        // A quoted key, as in JSON: "password": "x"
        if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
            let k = skip_spaces(b, j + 1);
            if k < b.len() && (b[k] == b':' || b[k] == b'=') {
                j += 1;
            }
        }
        j = skip_spaces(b, j);
        let mut separated = false;
        if j < b.len() && (b[j] == b'=' || b[j] == b':') {
            separated = true;
            j = skip_spaces(b, j + 1);
        }
        let value = if j < b.len() && (b[j] == b'\'' || b[j] == b'"') {
            Some((j + 1, closing_quote(b, j)))
        } else if separated || *word == "bearer" {
            let end = b[j..]
                .iter()
                .position(|c| c.is_ascii_whitespace() || b";&,)'\"".contains(c))
                .map_or(b.len(), |p| j + p);
            (end > j).then_some((j, end))
        } else {
            None
        };
        match value {
            Some((start, end)) => {
                out.push_str(&text[copied..start]);
                out.push_str(MASK);
                copied = end;
                i = end;
            }
            None => i = after,
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn mask_url_passwords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(p) = rest.find("://") {
        let (head, tail) = rest.split_at(p + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c == '/' || c == '?' || c == '#' || c == '\'' || c == '"' || c.is_whitespace())
            .unwrap_or(tail.len());
        let authority = &tail[..end];
        match authority
            .rfind('@')
            .and_then(|at| authority[..at].find(':').map(|colon| (colon, at)))
        {
            Some((colon, at)) => {
                out.push_str(&authority[..=colon]);
                out.push_str(MASK);
                out.push_str(&authority[at..]);
            }
            None => out.push_str(authority),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// At most `max` characters, marked with an ellipsis when cut.
pub fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

// ---------------------------------------------------------------- trace

/// What one action did so far: the stage it reached, time spent connecting,
/// connections lost on the way, and the failure of a statement inside a
/// result that still succeeded as a whole (a script stopping at statement 3).
pub struct Trace {
    pub action: &'static str,
    pub conn_id: String,
    pub database: String,
    /// Unix time in milliseconds.
    pub at: u64,
    pub started: Instant,
    state: Mutex<TraceState>,
}

#[derive(Default, Clone)]
pub struct TraceState {
    pub stage: Stage,
    pub connect_ms: Option<u64>,
    pub lost: Vec<String>,
    pub sql: Option<String>,
    pub failure: Option<Error>,
}

impl Trace {
    pub fn new(action: &'static str, conn_id: &str, database: &str, at: u64) -> Self {
        Trace {
            action,
            conn_id: conn_id.into(),
            database: database.into(),
            at,
            started: Instant::now(),
            state: Mutex::default(),
        }
    }

    pub fn state(&self) -> TraceState {
        self.state.lock().unwrap().clone()
    }

    fn update(&self, f: impl FnOnce(&mut TraceState)) {
        f(&mut self.state.lock().unwrap());
    }
}

tokio::task_local! {
    static CURRENT: Arc<Trace>;
}

/// Runs `f` with `trace` as the current action's trace.
pub async fn traced<F: std::future::Future>(trace: Arc<Trace>, f: F) -> F::Output {
    CURRENT.scope(trace, f).await
}

fn with_current(f: impl FnOnce(&Trace)) {
    let _ = CURRENT.try_with(|t| f(t));
}

pub fn set_stage(stage: Stage) {
    with_current(|t| t.update(|s| s.stage = stage));
}

/// The current action's name, for work it starts in the background.
pub fn current_action() -> &'static str {
    CURRENT.try_with(|t| t.action).unwrap_or("background job")
}

pub fn current_stage() -> Stage {
    CURRENT.try_with(|t| t.state().stage).unwrap_or_default()
}

/// A new connection opened after `took`; work on it is the run stage.
pub fn connected(took: Duration) {
    let ms = took.as_millis() as u64;
    with_current(|t| {
        t.update(|s| {
            s.connect_ms = Some(s.connect_ms.unwrap_or(0) + ms);
            s.stage = Stage::Run;
        })
    });
}

pub fn lost_connection(e: &Error) {
    with_current(|t| t.update(|s| s.lost.push(e.to_string())));
}

pub fn set_sql(sql: &str) {
    with_current(|t| t.update(|s| s.sql = Some(sql.to_string())));
}

/// A statement failed although the action returns normally.
pub fn statement_failed(e: &Error, sql: &str) {
    with_current(|t| {
        t.update(|s| {
            s.failure = Some(e.clone());
            s.sql = Some(sql.to_string());
        })
    });
}

/// The log's name for a command, for commands worth tracing.
pub fn action_label(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "query_run" => "query",
        "ask_run" => "Ask query",
        "ai_ask" => "Ask question",
        "databases" => "list databases",
        "schemas" => "list schemas",
        "tables" => "list tables",
        "columns" => "list columns",
        "indexes" => "list indexes",
        "catalog" => "load table and column names",
        "edits_apply" => "submit edits",
        "export_start" => "export",
        "import_start" => "import",
        "connection_test" => "test connection",
        _ => return None,
    })
}

// ---------------------------------------------------------------- log

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    /// Unix time in milliseconds when the action started.
    pub at: u64,
    /// "error", "warn" or "info".
    pub level: String,
    pub action: String,
    /// One line saying what happened.
    pub summary: String,
    #[serde(default)]
    pub connection: String,
    #[serde(default)]
    pub connection_id: String,
    /// host:port
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub database: String,
    pub ok: bool,
    pub elapsed_ms: u64,
    /// Time spent opening new connections, when the action opened any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_ms: Option<u64>,
    /// Connections that dropped during the action and were opened again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lost_connections: u32,
    /// The error of the first lost connection, masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
    /// The statement, masked and clipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql: Option<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The entry for a finished action, or None when there is nothing to say:
/// it succeeded on connections that were already open.
pub fn log_entry(
    trace: &Trace,
    state: &TraceState,
    failure: Option<&Error>,
    cfg: Option<&ConnectionConfig>,
    secrets: &[String],
) -> Option<LogEntry> {
    if failure.is_none() && state.connect_ms.is_none() && state.lost.is_empty() {
        return None;
    }
    let problem = failure.map(|e| Problem::new(e, state.stage, secrets));
    let lost = state.lost.len() as u32;
    let level = match failure {
        Some(Error::Cancelled | Error::Invalid(_)) => "info",
        Some(Error::ReadOnly(_)) => "warn",
        Some(_) => "error",
        None if lost > 0 => "warn",
        None => "info",
    };
    let summary = match (&problem, state.connect_ms) {
        (Some(p), _) => format!("{} failed {}: {}", trace.action, p.stage.words(), p.cause),
        (None, _) if lost > 0 => format!(
            "{} succeeded after {lost} lost connection{}",
            trace.action,
            if lost == 1 { "" } else { "s" }
        ),
        (None, Some(ms)) => format!("{}: opened a new connection in {}", trace.action, duration(ms)),
        (None, None) => trace.action.to_string(),
    };
    Some(LogEntry {
        at: trace.at,
        level: level.into(),
        action: trace.action.into(),
        summary,
        connection: cfg.map(|c| c.name.clone()).unwrap_or_default(),
        connection_id: trace.conn_id.clone(),
        server: cfg.map(|c| format!("{}:{}", c.host, c.port)).unwrap_or_default(),
        database: trace.database.clone(),
        ok: failure.is_none(),
        elapsed_ms: trace.started.elapsed().as_millis() as u64,
        connect_ms: state.connect_ms,
        lost_connections: lost,
        lost_with: state.lost.first().map(|e| clip(&redact(e, secrets), MAX_ERROR_CHARS)),
        problem,
        sql: state
            .sql
            .as_deref()
            .map(|s| clip(&redact(s.trim(), secrets), MAX_SQL_CHARS)),
    })
}

/// The diagnostic log: `log.jsonl` in the data folder, newest last, capped.
pub struct Log {
    file: JsonLines<LogEntry>,
}

impl Log {
    pub fn new(dir: &Path) -> Self {
        Log {
            file: JsonLines::new(dir.join("log.jsonl"), LOG_KEEP),
        }
    }

    pub fn append(&self, entry: &LogEntry) -> Result<()> {
        self.file.append(entry)
    }

    /// Every entry, oldest first.
    pub fn all(&self) -> Result<Vec<LogEntry>> {
        self.file.read_all()
    }
}

// ---------------------------------------------------------------- report

/// Something still running when the report was made.
pub struct Running {
    pub action: String,
    pub connection: String,
    pub database: String,
    pub stage: Stage,
    pub elapsed_ms: u64,
    /// Rows so far, for exports and imports.
    pub rows: Option<u64>,
    pub sql: Option<String>,
}

pub struct ConnectionLine {
    pub config: ConnectionConfig,
    /// "stored", "none" or "not read yet"; the Keychain is not read for this.
    pub password: &'static str,
    pub open_sessions: usize,
}

/// What the window shows, sent by the UI with the report request.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowState {
    pub tabs: Vec<WindowTab>,
    /// Error messages the status bar showed recently, oldest first.
    pub messages: Vec<WindowMessage>,
    pub user_agent: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowTab {
    pub kind: String,
    pub title: String,
    pub connection_id: String,
    pub database: String,
    pub running: bool,
    pub error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowMessage {
    pub at: u64,
    pub text: String,
}

pub struct ReportInput<'a> {
    /// Unix time in milliseconds.
    pub now: u64,
    /// The person's time zone, as minutes east of UTC.
    pub utc_offset_minutes: i32,
    pub version: &'a str,
    pub data_dir: &'a Path,
    /// Oldest first.
    pub log: &'a [LogEntry],
    /// Newest first.
    pub history: &'a [HistoryEntry],
    pub running: &'a [Running],
    pub connections: &'a [ConnectionLine],
    pub window: &'a WindowState,
    pub secrets: &'a [String],
}

const REPORT_PROBLEMS: usize = 20;
const REPORT_QUERIES: usize = 30;
const REPORT_LOG_LINES: usize = 100;

/// The issue report as plain text: problems first, with cause and next step,
/// then what is running, the connections, the window, recent queries and
/// the raw log.
pub fn render_report(r: &ReportInput) -> String {
    use std::fmt::Write as _;
    let off = r.utc_offset_minutes;
    let t = |ms: u64| local_time(ms, off);
    let mask = |s: &str, max: usize| clip(&redact(s, r.secrets), max);
    let names = |id: &str| {
        r.connections
            .iter()
            .find(|c| c.config.id == id)
            .map(|c| format!("\"{}\"", c.config.name))
            .unwrap_or_else(|| "(unknown connection)".into())
    };
    let mut o = String::new();
    let _ = writeln!(o, "QuietDB issue report");
    let _ = writeln!(o, "===================");
    let _ = writeln!(o, "Created   {} (UTC{})", t(r.now), offset_label(off));
    let _ = writeln!(
        o,
        "QuietDB    {} ({} {})",
        r.version,
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if !r.window.user_agent.is_empty() {
        let _ = writeln!(o, "Window    {}", r.window.user_agent);
    }
    let _ = writeln!(o, "Data      {}", r.data_dir.display());
    let _ = writeln!(
        o,
        "\nSaved on this computer only. It never holds passwords, tokens or query results;\nSQL and error messages are included with secrets masked. Read it before you share it.\n"
    );

    section(&mut o, "Problems (newest first)");
    let problems: Vec<&LogEntry> = r
        .log
        .iter()
        .rev()
        .filter(|e| e.level != "info")
        .take(REPORT_PROBLEMS)
        .collect();
    if problems.is_empty() {
        let _ = writeln!(o, "None recorded.");
    }
    for e in problems {
        let place = if e.database.is_empty() {
            format!("\"{}\"", e.connection)
        } else {
            format!("\"{}\" / {}", e.connection, e.database)
        };
        let server = if e.server.is_empty() {
            String::new()
        } else {
            format!(" ({})", e.server)
        };
        let _ = writeln!(o, "{}  {} on {place}{server}", t(e.at), e.summary);
        let mut timing = format!("took {}", duration(e.elapsed_ms));
        if let Some(c) = e.connect_ms {
            let _ = write!(timing, ", {} of it connecting", duration(c));
        }
        if e.lost_connections > 0 {
            let _ = write!(
                timing,
                ", {} lost connection{} on the way",
                e.lost_connections,
                if e.lost_connections == 1 { "" } else { "s" }
            );
        }
        let _ = writeln!(o, "  Timing: {timing}");
        if let Some(p) = &e.problem {
            let _ = writeln!(o, "  Cause:  {}", p.cause);
            let _ = writeln!(o, "  Error:  {}", indent(&mask(&p.error, MAX_ERROR_CHARS), 10));
            let _ = writeln!(o, "  Next:   {}", p.hint);
        } else if let Some(l) = &e.lost_with {
            let _ = writeln!(o, "  Lost:   {}", indent(&mask(l, MAX_ERROR_CHARS), 10));
        }
        if let Some(sql) = &e.sql {
            let _ = writeln!(o, "  SQL:    {}", indent(&mask(sql, MAX_SQL_CHARS), 10));
        }
        let _ = writeln!(o);
    }

    section(&mut o, "Running now");
    if r.running.is_empty() {
        let _ = writeln!(o, "Nothing.");
    }
    for x in r.running {
        let db = if x.database.is_empty() {
            String::new()
        } else {
            format!(" / {}", x.database)
        };
        let rows = x.rows.map(|n| format!(", {n} rows so far")).unwrap_or_default();
        let _ = writeln!(
            o,
            "{} on \"{}\"{db}: running for {}, {}{rows}",
            x.action,
            x.connection,
            duration(x.elapsed_ms),
            x.stage.words()
        );
        if let Some(sql) = &x.sql {
            let _ = writeln!(o, "  SQL:    {}", indent(&mask(sql, MAX_SQL_CHARS), 10));
        }
    }

    section(&mut o, "Connections");
    if r.connections.is_empty() {
        let _ = writeln!(o, "None saved.");
    }
    for c in r.connections {
        let k = &c.config;
        let _ = writeln!(
            o,
            "\"{}\": {} at {}:{}, user {}, database {}, SSL {:?}, {}, password {}, {} open session{}",
            k.name,
            k.engine.label(),
            k.host,
            k.port,
            if k.user.is_empty() { "(none)" } else { &k.user },
            if k.database.is_empty() {
                "(server default)"
            } else {
                &k.database
            },
            k.ssl_mode,
            if k.read_only { "read-only" } else { "writable" },
            c.password,
            c.open_sessions,
            if c.open_sessions == 1 { "" } else { "s" }
        );
    }

    section(&mut o, "Window");
    if r.window.tabs.is_empty() {
        let _ = writeln!(o, "No tabs open.");
    }
    for tab in &r.window.tabs {
        let db = if tab.database.is_empty() {
            String::new()
        } else {
            format!(" / {}", tab.database)
        };
        let _ = writeln!(
            o,
            "{} tab \"{}\" on {}{db}{}",
            tab.kind,
            tab.title,
            names(&tab.connection_id),
            if tab.running { ", running" } else { "" }
        );
        if let Some(e) = tab.error.as_deref().filter(|e| !e.is_empty()) {
            let _ = writeln!(o, "  Shows error: {}", indent(&mask(e, MAX_ERROR_CHARS), 15));
        }
    }
    if !r.window.messages.is_empty() {
        let _ = writeln!(o, "Error messages shown in the status bar (oldest first):");
        for m in &r.window.messages {
            let _ = writeln!(o, "  {}  {}", t(m.at), mask(&m.text, MAX_ERROR_CHARS));
        }
    }

    section(&mut o, "Recent queries (newest first)");
    if r.history.is_empty() {
        let _ = writeln!(o, "None.");
    }
    for h in r.history.iter().take(REPORT_QUERIES) {
        let outcome = match (&h.problem, h.ok) {
            (_, true) => match h.rows {
                Some(n) => format!("ok, {n} row{}", if n == 1 { "" } else { "s" }),
                None => "ok".into(),
            },
            (Some(p), false) => format!("FAILED: {}", p.cause),
            (None, false) => "FAILED".into(),
        };
        let db = if h.database.is_empty() {
            String::new()
        } else {
            format!(" / {}", h.database)
        };
        let _ = writeln!(
            o,
            "{}  \"{}\"{db}  {}  {}",
            t(h.at),
            h.connection_name,
            duration(h.elapsed_ms),
            outcome
        );
        let _ = writeln!(o, "  {}", indent(&mask(&h.sql, 300), 2));
    }

    section(&mut o, "Log (newest last, JSON Lines)");
    let start = r.log.len().saturating_sub(REPORT_LOG_LINES);
    for e in &r.log[start..] {
        let line = serde_json::to_string(e).unwrap_or_default();
        let _ = writeln!(o, "{}", redact(&line, r.secrets));
    }
    o
}

/// A titled section, after one blank line.
fn section(o: &mut String, title: &str) {
    if !o.ends_with("\n\n") {
        o.push('\n');
    }
    o.push_str(title);
    o.push('\n');
    o.push_str(&"-".repeat(title.chars().count()));
    o.push('\n');
}

/// Continuation lines start under the first line's text.
fn indent(text: &str, by: usize) -> String {
    text.lines().collect::<Vec<_>>().join(&format!("\n{}", " ".repeat(by)))
}

/// 850 ms, 4.2 s, 3 min 5 s
pub fn duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else {
        format!("{} min {} s", ms / 60_000, ms % 60_000 / 1000)
    }
}

/// Calendar date and time of a Unix time in ms, shifted by `offset` minutes.
fn civil(ms: u64, offset: i32) -> (i64, i64, i64, i64, i64, i64) {
    let secs = (ms / 1000) as i64 + offset as i64 * 60;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to civil date, from Howard Hinnant's chrono-compatible algorithms.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// "2026-12-14 12:20:27" in the time zone `offset` minutes east of UTC.
pub fn local_time(ms: u64, offset: i32) -> String {
    let (y, mo, d, h, mi, s) = civil(ms, offset);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// "2026-12-14-122027", for file names.
pub fn file_stamp(ms: u64, offset: i32) -> String {
    let (y, mo, d, h, mi, s) = civil(ms, offset);
    format!("{y:04}-{mo:02}-{d:02}-{h:02}{mi:02}{s:02}")
}

fn offset_label(offset: i32) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let a = offset.unsigned_abs();
    format!("{sign}{:02}:{:02}", a / 60, a % 60)
}

/// Opens a file in its default app (TextEdit for a report).
pub fn open_file(path: &Path) -> Result<()> {
    let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let mut child = std::process::Command::new(program).arg(path).spawn()?;
    // Reap it once it exits, so it does not linger as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brief: the log and the issue report never hold passwords or tokens.
    #[test]
    fn redact_masks_passwords_tokens_and_url_credentials() {
        let masked = [
            (
                "ALTER USER app_reader WITH PASSWORD 'n3w''pa55'",
                "ALTER USER app_reader WITH PASSWORD '***'",
            ),
            (
                "CREATE USER 'etl'@'%' IDENTIFIED BY \"s3cret\"",
                "CREATE USER 'etl'@'%' IDENTIFIED BY \"***\"",
            ),
            (
                "host=db.internal port=5432 password=hunter2 sslmode=require",
                "host=db.internal port=5432 password=*** sslmode=require",
            ),
            (
                "postgres://bob:hunter2@db.internal:5432/app",
                "postgres://bob:***@db.internal:5432/app",
            ),
            ("Authorization: Bearer eyJhbGciOi.abc", "Authorization: Bearer ***"),
            (
                "{\"api_key\": \"k-123\", \"rows\": 3}",
                "{\"api_key\": \"***\", \"rows\": 3}",
            ),
            (
                "select * from sessions where token = 'a1b2c3'",
                "select * from sessions where token = '***'",
            ),
        ];
        for (text, want) in masked {
            assert_eq!(redact(text, &[]), want, "{text}");
        }
        // Words that only mention a secret stay readable.
        for text in [
            "db error: FATAL: password authentication failed for user \"bob\"",
            "update tokens set used = true",
            "postgres://db.internal:5432/app",
        ] {
            assert_eq!(redact(text, &[]), text);
        }
        assert_eq!(
            redact("could not sign in as bob with hunter2!", &["hunter2".into()]),
            "could not sign in as bob with ***!"
        );
    }

    /// The History panel showed 12:20:27 PM, in UTC+2, for this entry.
    #[test]
    fn local_time_matches_the_window() {
        assert_eq!(local_time(1_797_243_627_582, 120), "2026-12-14 12:20:27");
        assert_eq!(file_stamp(1_797_243_627_582, 120), "2026-12-14-122027");
        // 2024-02-29T23:30:00Z is already March 1 at UTC+1.
        assert_eq!(local_time(1_709_249_400_000, 60), "2024-03-01 00:30:00");
        assert_eq!(local_time(1_709_249_400_000, -300), "2024-02-29 18:30:00");
    }
}
