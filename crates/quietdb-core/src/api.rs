//! The application API. Every UI action is one named command with JSON
//! arguments, dispatched by [`App::dispatch`]. The Tauri shell and the dev
//! bridge both call this, so they behave identically.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::sync::OnceCell;

use crate::ai;
use crate::diag::{self, Stage, Trace, is_connection_lost};
use crate::dialect::Dialect;
use crate::driver::{self, CancelFlag, Canceller, DbSession};
use crate::error::{Error, Result};
use crate::export;
use crate::format::{self, FormatOptions};
use crate::history::{History, HistoryEntry};
use crate::import::{self, CsvOptions, ImportOptions};
use crate::model::{ColumnMeta, ConnectionConfig, Row, SchemaInfo, StatementResult, TableRef};
use crate::sqlgen::{self, RowEdit};
use crate::sqltext;
use crate::store::{self, ConnectionStore, SecretStore};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct SessionKey {
    conn: String,
    database: String,
    /// "meta" for introspection, otherwise the editor tab that owns it.
    purpose: String,
}

type SessionCell = Arc<OnceCell<Arc<dyn DbSession>>>;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct JobStatus {
    state: &'static str,
    rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Error>,
}

struct Job {
    cancel: CancelFlag,
    progress: Arc<AtomicU64>,
    finished: Option<std::result::Result<Json, Error>>,
    trace: Arc<Trace>,
}

pub struct App {
    data_dir: PathBuf,
    connections: ConnectionStore,
    secrets: Arc<dyn SecretStore>,
    password_cache: Mutex<HashMap<String, Option<String>>>,
    sessions: Mutex<HashMap<SessionKey, SessionCell>>,
    /// Connections as last listed, to notice edits made outside the app
    listed: Mutex<HashMap<String, ConnectionConfig>>,
    running: Mutex<HashMap<String, Arc<dyn Canceller>>>,
    jobs: Arc<Mutex<HashMap<String, Job>>>,
    history: History,
    log: Arc<diag::Log>,
    /// Actions still running, for the issue report.
    inflight: Mutex<HashMap<u64, Arc<Trace>>>,
    next_trace: AtomicU64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn args<T: DeserializeOwned>(v: Json) -> Result<T> {
    serde_json::from_value(v).map_err(|e| Error::invalid(format!("bad arguments: {e}")))
}

fn ok<T: Serialize>(v: T) -> Result<Json> {
    Ok(serde_json::to_value(v)?)
}

/// Opens a connection, noting on the current action's trace that it is
/// connecting and, once open, how long that took.
async fn open(cfg: &ConnectionConfig, password: Option<&str>, database: Option<&str>) -> Result<Arc<dyn DbSession>> {
    diag::set_stage(Stage::Connect);
    let started = Instant::now();
    let s = driver::connect(cfg, password, database).await?;
    diag::connected(started.elapsed());
    Ok(s)
}

/// Pauses, in milliseconds, before each new connection when one was dropped or
/// reset. A tunnel can reset several connections in a row while it recovers,
/// so a single immediate retry is not enough.
const RECONNECT_PAUSES: [u64; 2] = [300, 1000];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
    schema: String,
    #[serde(default)]
    table: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
    session_id: String,
    sql: String,
    #[serde(default = "default_max_rows")]
    max_rows: usize,
    /// Table the editor opened, to make results editable when the engine does
    /// not report column origins.
    #[serde(default)]
    table_hint: Option<TableRef>,
}

fn default_max_rows() -> usize {
    500
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunOutcome {
    results: Vec<StatementResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Error>,
    /// Index of the statement that failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    error_index: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
    target: crate::model::EditTarget,
    edits: Vec<RowEdit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
    #[serde(default)]
    sql: Option<String>,
    #[serde(default)]
    table: Option<TableRef>,
    path: PathBuf,
    options: FormatOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
    table: TableRef,
    path: PathBuf,
    options: ImportOptions,
}

impl App {
    pub fn new(data_dir: &Path, secrets: Arc<dyn SecretStore>) -> Self {
        App {
            data_dir: data_dir.to_path_buf(),
            connections: ConnectionStore::new(data_dir),
            secrets,
            password_cache: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            listed: Mutex::new(HashMap::new()),
            running: Mutex::new(HashMap::new()),
            jobs: Arc::new(Mutex::new(HashMap::new())),
            history: History::new(data_dir),
            log: Arc::new(diag::Log::new(data_dir)),
            inflight: Mutex::new(HashMap::new()),
            next_trace: AtomicU64::new(0),
        }
    }

    /// Runs one command. Commands that reach a database are traced: when one
    /// fails, opens a connection or loses one, a line goes to the diagnostic
    /// log (see [`diag`]).
    pub async fn dispatch(&self, cmd: &str, a: Json) -> Result<Json> {
        let Some(action) = diag::action_label(cmd) else {
            return self.handle(cmd, a).await;
        };
        let text = |v: &Json| v.as_str().unwrap_or_default().to_string();
        // A connection being tested may not be saved yet: its settings and
        // typed password come with the command.
        let tested = (cmd == "connection_test")
            .then(|| serde_json::from_value::<ConnectionConfig>(a["config"].clone()).ok())
            .flatten();
        let typed_password = a["password"].as_str().map(str::to_string);
        let conn_id = tested.as_ref().map_or_else(|| text(&a["connId"]), |c| c.id.clone());
        let trace = Arc::new(Trace::new(action, &conn_id, &text(&a["database"]), now_ms()));
        let id = self.next_trace.fetch_add(1, Ordering::Relaxed);
        self.inflight.lock().unwrap().insert(id, trace.clone());
        let res = diag::traced(trace.clone(), self.handle(cmd, a)).await;
        self.inflight.lock().unwrap().remove(&id);
        let state = trace.state();
        let failure = match &res {
            Err(e) => Some(e),
            Ok(_) => state.failure.as_ref(),
        };
        let cfg = tested.or_else(|| self.config(&conn_id).ok());
        let mut secrets = self.known_passwords();
        secrets.extend(typed_password);
        if let Some(entry) = diag::log_entry(&trace, &state, failure, cfg.as_ref(), &secrets) {
            let _ = self.log.append(&entry);
        }
        res
    }

    async fn handle(&self, cmd: &str, a: Json) -> Result<Json> {
        match cmd {
            "connections_list" => ok(self.connections_list()?),
            "connection_save" => self.connection_save(a),
            "connection_delete" => self.connection_delete(a).await,
            "connection_test" => self.connection_test(a).await,
            "connection_close" => {
                let id: String = args::<IdArg>(a)?.id;
                self.close_sessions(|k| k.conn == id);
                ok(())
            }
            "session_close" => {
                let a: SessionArg = args(a)?;
                self.close_sessions(|k| k.purpose == a.session_id);
                ok(())
            }
            "databases" => {
                let a: ConnArgs = args(a)?;
                let cfg = self.config(&a.conn_id)?;
                let dbs = match cfg.database_scope() {
                    Some(db) if cfg.engine.has_database_level() => vec![db.to_string()],
                    _ => {
                        self.with_meta(&a.conn_id, &a.database, |s| async move { s.databases().await })
                            .await?
                    }
                };
                ok(
                    json!({ "databases": dbs, "default": cfg.database, "hasDatabaseLevel": cfg.engine.has_database_level() }),
                )
            }
            "schemas" => {
                let a: ConnArgs = args(a)?;
                let cfg = self.config(&a.conn_id)?;
                // MySQL schemas are its databases, so the scope applies here.
                if let Some(db) = cfg.database_scope().filter(|_| !cfg.engine.has_database_level()) {
                    return ok(vec![SchemaInfo {
                        name: db.to_string(),
                        system: false,
                    }]);
                }
                ok(self
                    .with_meta(&a.conn_id, &a.database, |s| async move { s.schemas().await })
                    .await?)
            }
            "tables" => {
                let a: SchemaArgs = args(a)?;
                let schema = &a.schema;
                ok(self
                    .with_meta(&a.conn_id, &a.database, |s| async move { s.tables(schema).await })
                    .await?)
            }
            "columns" => {
                let a: SchemaArgs = args(a)?;
                let (schema, table) = (&a.schema, &a.table);
                ok(self
                    .with_meta(
                        &a.conn_id,
                        &a.database,
                        |s| async move { s.columns(schema, table).await },
                    )
                    .await?)
            }
            "indexes" => {
                let a: SchemaArgs = args(a)?;
                let (schema, table) = (&a.schema, &a.table);
                ok(self
                    .with_meta(
                        &a.conn_id,
                        &a.database,
                        |s| async move { s.indexes(schema, table).await },
                    )
                    .await?)
            }
            "catalog" => {
                let a: ConnArgs = args(a)?;
                let cfg = self.config(&a.conn_id)?;
                let system = cfg.show_system_schemas;
                let only = cfg.database_scope().filter(|_| !cfg.engine.has_database_level());
                ok(self
                    .with_meta(
                        &a.conn_id,
                        &a.database,
                        |s| async move { s.catalog(system, only).await },
                    )
                    .await?)
            }
            "query_run" => self.query_run(args(a)?).await,
            "ask_run" => self.ask_run(args(a)?).await,
            "ai_ask" => self.ai_ask(args(a)?).await,
            "ai_context_get" => self.context_get(),
            "ai_context_save" => {
                let text = args::<ContextArg>(a)?.text;
                let path = self.context_path();
                store::write_atomic(&path, text.as_bytes())?;
                self.context_get()
            }
            "ai_context_reset" => {
                store::write_atomic(&self.context_path(), ai::DEFAULT_NOTE.as_bytes())?;
                self.context_get()
            }
            "query_cancel" => {
                let a: SessionArg = args(a)?;
                let c = self.running.lock().unwrap().get(&a.session_id).cloned();
                if let Some(c) = c {
                    c.cancel().await?;
                }
                ok(())
            }
            "statement_at" => {
                // The editor counts UTF-16 code units; the lexer counts bytes.
                let a: StatementAtArgs = args(a)?;
                let cursor = utf16_to_byte(&a.sql, a.cursor);
                ok(sqltext::statement_at(&a.sql, a.dialect, cursor)
                    .map(|s| json!({ "from": byte_to_utf16(&a.sql, s.start), "to": byte_to_utf16(&a.sql, s.end) })))
            }
            "edits_preview" => {
                let a: EditArgs = args(a)?;
                let cfg = self.writable(&a.conn_id)?;
                ok(sqlgen::generate(cfg.engine.dialect(), &a.target, &a.edits)?)
            }
            "edits_apply" => self.edits_apply(args(a)?).await,
            "format_rows" => {
                let a: FormatArgs = args(a)?;
                ok(format::format_rows(a.options, &a.columns, &a.rows)?)
            }
            "export_start" => self.export_start(args(a)?).await,
            "import_preview" => {
                let a: ImportPreviewArgs = args(a)?;
                ok(import::preview(&a.path, &a.options, 20)?)
            }
            "import_start" => self.import_start(args(a)?).await,
            "job_status" => self.job_status(&args::<IdArg>(a)?.id),
            "job_cancel" => {
                let id = args::<IdArg>(a)?.id;
                if let Some(j) = self.jobs.lock().unwrap().get(&id) {
                    j.cancel.cancel();
                }
                ok(())
            }
            "history_list" => {
                let a: HistoryArgs = args(a)?;
                ok(self
                    .history
                    .list(a.conn_id.as_deref(), a.query.as_deref(), a.limit.unwrap_or(500))?)
            }
            "history_clear" => ok(self.history.clear()?),
            "report_create" => self.report_create(args(a)?),
            other => Err(Error::invalid(format!("unknown command {other}"))),
        }
    }

    // ---------------------------------------------------------------- connections

    fn config(&self, id: &str) -> Result<ConnectionConfig> {
        self.connections
            .load()?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| Error::NotFound(format!("Connection {id} not found")))
    }

    fn writable(&self, id: &str) -> Result<ConnectionConfig> {
        let cfg = self.config(id)?;
        if cfg.read_only {
            return Err(Error::ReadOnly(format!("Connection \"{}\" is read-only", cfg.name)));
        }
        Ok(cfg)
    }

    fn password(&self, id: &str) -> Result<Option<String>> {
        if let Some(p) = self.password_cache.lock().unwrap().get(id) {
            return Ok(p.clone());
        }
        let p = self.secrets.get(id)?;
        self.password_cache.lock().unwrap().insert(id.to_string(), p.clone());
        Ok(p)
    }

    /// Passwords already read, to mask in logs and reports. The Keychain is
    /// not asked for this.
    fn known_passwords(&self) -> Vec<String> {
        self.password_cache
            .lock()
            .unwrap()
            .values()
            .filter_map(|p| p.clone())
            .collect()
    }

    /// Lists saved connections. A connection whose settings changed on disk
    /// since the last listing is disconnected, so settings such as read-only
    /// apply right away.
    fn connections_list(&self) -> Result<Vec<ConnectionConfig>> {
        let all = self.connections.load()?;
        let mut listed = self.listed.lock().unwrap();
        let stale: Vec<String> = listed
            .iter()
            .filter(|(id, old)| all.iter().find(|c| &c.id == *id) != Some(*old))
            .map(|(id, _)| id.clone())
            .collect();
        *listed = all.iter().map(|c| (c.id.clone(), c.clone())).collect();
        drop(listed);
        for id in stale {
            self.close_sessions(|k| k.conn == id);
        }
        Ok(all)
    }

    fn connection_save(&self, a: Json) -> Result<Json> {
        #[derive(Deserialize)]
        struct A {
            config: ConnectionConfig,
            /// None keeps the stored password, Some("") removes it.
            password: Option<String>,
        }
        let A { mut config, password } = args(a)?;
        if config.name.trim().is_empty() {
            return Err(Error::invalid("Name is required"));
        }
        if config.host.trim().is_empty() {
            return Err(Error::invalid("Host is required"));
        }
        if config.id.is_empty() {
            config.id = uuid::Uuid::new_v4().to_string();
        }
        if let Some(p) = &password {
            if p.is_empty() {
                self.secrets.delete(&config.id)?;
            } else {
                self.secrets.set(&config.id, p)?;
            }
            self.password_cache
                .lock()
                .unwrap()
                .insert(config.id.clone(), Some(p.clone()).filter(|p| !p.is_empty()));
        }
        let mut all = self.connections.load()?;
        match all.iter_mut().find(|c| c.id == config.id) {
            Some(existing) => *existing = config.clone(),
            None => all.push(config.clone()),
        }
        self.connections.save(&all)?;
        // Settings such as read-only apply at connect time: reconnect lazily.
        let id = config.id.clone();
        self.close_sessions(|k| k.conn == id);
        ok(config)
    }

    async fn connection_delete(&self, a: Json) -> Result<Json> {
        let id = args::<IdArg>(a)?.id;
        self.close_sessions(|k| k.conn == id);
        let mut all = self.connections.load()?;
        all.retain(|c| c.id != id);
        self.connections.save(&all)?;
        self.secrets.delete(&id)?;
        self.password_cache.lock().unwrap().remove(&id);
        ok(())
    }

    async fn connection_test(&self, a: Json) -> Result<Json> {
        #[derive(Deserialize)]
        struct A {
            config: ConnectionConfig,
            password: Option<String>,
        }
        let A { config, password } = args(a)?;
        let password = match password {
            Some(p) => Some(p),
            None if !config.id.is_empty() => self.password(&config.id)?,
            None => None,
        };
        let started = Instant::now();
        let s = open(&config, password.as_deref(), None).await?;
        let r = s.run("SELECT version()", 1).await?;
        let version = r
            .rows
            .first()
            .and_then(|r| r.first().cloned().flatten())
            .unwrap_or_default();
        ok(json!({ "version": version, "elapsedMs": started.elapsed().as_millis() as u64 }))
    }

    fn close_sessions(&self, pred: impl Fn(&SessionKey) -> bool) {
        self.sessions.lock().unwrap().retain(|k, _| !pred(k));
    }

    async fn session(&self, conn: &str, database: &str, purpose: &str) -> Result<Arc<dyn DbSession>> {
        self.session_with(conn, database, purpose, false).await
    }

    /// `ask_only` sessions are read-only whatever the connection says and stop
    /// statements after [`ai::ASK_TIMEOUT_MS`].
    async fn session_with(
        &self,
        conn: &str,
        database: &str,
        purpose: &str,
        ask_only: bool,
    ) -> Result<Arc<dyn DbSession>> {
        let key = SessionKey {
            conn: conn.into(),
            database: database.into(),
            purpose: purpose.into(),
        };
        let cell = self.sessions.lock().unwrap().entry(key).or_default().clone();
        let s = cell
            .get_or_try_init(|| async {
                if ask_only {
                    return self.connect_ask(conn, database).await;
                }
                let cfg = self.config(conn)?;
                let pw = self.password(conn)?;
                open(&cfg, pw.as_deref(), Some(database)).await
            })
            .await?;
        diag::set_stage(Stage::Run);
        Ok(s.clone())
    }

    fn evict(&self, conn: &str, database: &str, purpose: &str) {
        self.close_sessions(|k| k.conn == conn && k.database == database && k.purpose == purpose);
    }

    /// Runs an introspection call on the shared metadata session.
    async fn with_meta<T, F, Fut>(&self, conn: &str, database: &str, f: F) -> Result<T>
    where
        F: Fn(Arc<dyn DbSession>) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        self.with_reconnect(conn, database, "meta", false, f).await
    }

    /// Runs `f` on a session, opening a fresh one and trying again when the
    /// connection was dropped or reset, whether while opening it or while
    /// using it (laptop sleep, server restart, a tunnel
    /// resetting connections for a moment). Only for work that is safe to
    /// repeat: introspection and read-only queries.
    async fn with_reconnect<T, F, Fut>(
        &self,
        conn: &str,
        database: &str,
        purpose: &str,
        ask_only: bool,
        f: F,
    ) -> Result<T>
    where
        F: Fn(Arc<dyn DbSession>) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let mut pauses = RECONNECT_PAUSES.iter();
        loop {
            let res = match self.session_with(conn, database, purpose, ask_only).await {
                Ok(s) => f(s).await,
                Err(e) => Err(e),
            };
            match res {
                Err(e) if is_connection_lost(&e) => {
                    diag::lost_connection(&e);
                    self.evict(conn, database, purpose);
                    match pauses.next() {
                        Some(ms) => tokio::time::sleep(std::time::Duration::from_millis(*ms)).await,
                        None => {
                            let name = self.config(conn).map(|c| c.name).unwrap_or_default();
                            return Err(Error::Db(format!(
                                "Lost the connection to \"{name}\" {} times in a row ({e}). Check the network or tunnel to this database, then try again.",
                                RECONNECT_PAUSES.len() + 1
                            )));
                        }
                    }
                }
                r => return r,
            }
        }
    }

    async fn connect_ask(&self, conn: &str, database: &str) -> Result<Arc<dyn DbSession>> {
        let mut cfg = self.config(conn)?;
        cfg.read_only = true;
        let pw = self.password(conn)?;
        let s = open(&cfg, pw.as_deref(), Some(database)).await?;
        // Setting the time limit is still part of opening the session.
        diag::set_stage(Stage::Connect);
        s.execute(&ai::timeout_statement(cfg.engine.dialect())).await?;
        diag::set_stage(Stage::Run);
        Ok(s)
    }

    /// A fresh connection for one transactional job (edits, import, export),
    /// so nothing else can interleave with it.
    async fn dedicated(&self, conn: &str, database: &str) -> Result<Arc<dyn DbSession>> {
        let cfg = self.config(conn)?;
        let pw = self.password(conn)?;
        open(&cfg, pw.as_deref(), Some(database)).await
    }

    // ---------------------------------------------------------------- queries

    async fn query_run(&self, a: RunArgs) -> Result<Json> {
        let cfg = self.config(&a.conn_id)?;
        let dialect = cfg.engine.dialect();
        let spans = sqltext::split(&a.sql, dialect);
        if spans.is_empty() {
            return Err(Error::invalid("Nothing to run"));
        }
        let statements: Vec<&str> = spans.iter().map(|s| &a.sql[s.start..s.end]).collect();
        if cfg.read_only
            && let Some(w) = statements.iter().find(|s| sqltext::is_write(s, dialect))
        {
            let kw = sqltext::leading_keyword(w, dialect).unwrap_or_default();
            return Err(Error::ReadOnly(format!(
                "Connection \"{}\" is read-only: {kw} statements are blocked. Turn off read-only in the connection settings to write.",
                cfg.name
            )));
        }
        diag::set_sql(&a.sql);
        let asked = Instant::now();
        let session = match self.session(&a.conn_id, &a.database, &a.session_id).await {
            Ok(s) => s,
            Err(e) => {
                // Not reaching the server is the failure people most need to see.
                let _ = self.history.append(&HistoryEntry {
                    at: now_ms(),
                    connection_id: cfg.id.clone(),
                    connection_name: cfg.name.clone(),
                    database: a.database.clone(),
                    sql: a.sql.trim().to_string(),
                    elapsed_ms: asked.elapsed().as_millis() as u64,
                    ok: false,
                    rows: None,
                    problem: Some(diag::Problem::new(&e, diag::current_stage(), &self.known_passwords())),
                });
                return Err(e);
            }
        };
        self.running
            .lock()
            .unwrap()
            .insert(a.session_id.clone(), session.canceller());
        let started = Instant::now();
        let mut out = RunOutcome {
            results: Vec::new(),
            error: None,
            error_index: None,
        };
        let mut problem = None;
        for (i, st) in statements.iter().enumerate() {
            diag::set_stage(Stage::Run);
            match session.run(st, a.max_rows.max(1)).await {
                Ok(mut r) => {
                    if r.has_rows() {
                        self.annotate_editable(&cfg, &a, &mut r).await;
                    }
                    out.results.push(r);
                }
                Err(e) => {
                    if is_connection_lost(&e) {
                        self.evict(&a.conn_id, &a.database, &a.session_id);
                    }
                    diag::statement_failed(&e, st);
                    problem = Some(diag::Problem::new(&e, Stage::Run, &self.known_passwords()));
                    out.error = Some(e);
                    out.error_index = Some(i);
                    break;
                }
            }
        }
        self.running.lock().unwrap().remove(&a.session_id);
        let rows = out.results.last().and_then(|r| {
            if r.has_rows() {
                Some(r.rows.len() as u64)
            } else {
                r.affected
            }
        });
        let _ = self.history.append(&HistoryEntry {
            at: now_ms(),
            connection_id: cfg.id.clone(),
            connection_name: cfg.name.clone(),
            database: a.database.clone(),
            sql: a.sql.trim().to_string(),
            elapsed_ms: started.elapsed().as_millis() as u64,
            ok: out.error.is_none(),
            rows,
            problem,
        });
        ok(out)
    }

    async fn annotate_editable(&self, cfg: &ConnectionConfig, a: &RunArgs, r: &mut StatementResult) {
        if cfg.read_only {
            r.not_editable_reason = Some(format!("Connection \"{}\" is read-only", cfg.name));
            return;
        }
        let meta = match self.session(&a.conn_id, &a.database, "meta").await {
            Ok(s) => s,
            Err(e) => {
                r.not_editable_reason = Some(e.to_string());
                return;
            }
        };
        match driver::resolve_edit_target(meta.as_ref(), &r.columns, a.table_hint.as_ref()).await {
            Ok(t) => r.edit_target = Some(t),
            Err(reason) => r.not_editable_reason = Some(reason),
        }
    }

    async fn edits_apply(&self, a: EditArgs) -> Result<Json> {
        let cfg = self.writable(&a.conn_id)?;
        let statements = sqlgen::generate(cfg.engine.dialect(), &a.target, &a.edits)?;
        if statements.is_empty() {
            return ok(Vec::<u64>::new());
        }
        let started = Instant::now();
        let sql = statements
            .iter()
            .map(|s| format!("{};", s.sql))
            .collect::<Vec<_>>()
            .join("\n");
        diag::set_sql(&sql);
        let res = match self.dedicated(&a.conn_id, &a.database).await {
            Ok(session) => driver::execute_transaction(session.as_ref(), &statements).await,
            Err(e) => Err(e),
        };
        let _ = self.history.append(&HistoryEntry {
            at: now_ms(),
            connection_id: cfg.id.clone(),
            connection_name: cfg.name.clone(),
            database: a.database.clone(),
            sql,
            elapsed_ms: started.elapsed().as_millis() as u64,
            ok: res.is_ok(),
            rows: res.as_ref().ok().map(|counts| counts.iter().sum()),
            problem: res
                .as_ref()
                .err()
                .map(|e| diag::Problem::new(e, diag::current_stage(), &self.known_passwords())),
        });
        ok(res?)
    }

    // ---------------------------------------------------------------- ask

    fn context_path(&self) -> PathBuf {
        self.data_dir.join("context").join("shop.md")
    }

    /// The shop note. The shipped text is copied to the data folder on
    /// first use, so the person's edits survive app updates. A copy the person
    /// never edited follows later shipped versions: `shop.shipped.md`
    /// remembers which text was copied.
    fn context_get(&self) -> Result<Json> {
        let path = self.context_path();
        let shipped = path.with_file_name("shop.shipped.md");
        if !path.exists() {
            store::write_atomic(&path, ai::DEFAULT_NOTE.as_bytes())?;
            store::write_atomic(&shipped, ai::DEFAULT_NOTE.as_bytes())?;
        } else if let Ok(old) = std::fs::read_to_string(&shipped)
            && old != ai::DEFAULT_NOTE
            && std::fs::read_to_string(&path)? == old
        {
            store::write_atomic(&path, ai::DEFAULT_NOTE.as_bytes())?;
            store::write_atomic(&shipped, ai::DEFAULT_NOTE.as_bytes())?;
        }
        let text = std::fs::read_to_string(&path)?;
        ok(json!({ "text": text, "path": path, "edited": text != ai::DEFAULT_NOTE }))
    }

    /// Runs one read-only query for the Ask tab, whatever the connection's own
    /// setting: only statements that read are accepted, the session itself is
    /// read-only, and the server stops it after 30 seconds.
    async fn ask_run(&self, a: AskRunArgs) -> Result<Json> {
        let cfg = self.config(&a.conn_id)?;
        let dialect = cfg.engine.dialect();
        let spans = sqltext::split(&a.sql, dialect);
        if spans.len() != 1 {
            return Err(Error::invalid(if spans.is_empty() {
                "Nothing to run"
            } else {
                "Ask runs one statement at a time"
            }));
        }
        let sql = &a.sql[spans[0].start..spans[0].end];
        if !sqltext::is_pure_read(sql, dialect) {
            return Err(Error::ReadOnly(
                "The Ask tab only runs queries that read data (SELECT, WITH, SHOW, EXPLAIN). Use a console to write."
                    .into(),
            ));
        }
        diag::set_sql(sql);
        let started = Instant::now();
        let session_id = &a.session_id;
        let max_rows = a.max_rows.max(1);
        let res = self
            .with_reconnect(&a.conn_id, &a.database, session_id, true, |session| async move {
                self.running
                    .lock()
                    .unwrap()
                    .insert(session_id.clone(), session.canceller());
                let r = session.run(sql, max_rows).await;
                self.running.lock().unwrap().remove(session_id);
                r
            })
            .await;
        let res = match res {
            Err(Error::Cancelled) if started.elapsed().as_millis() as u64 + 1000 >= ai::ASK_TIMEOUT_MS => {
                Err(Error::Db(format!(
                    "The query ran longer than {} seconds and was stopped.",
                    ai::ASK_TIMEOUT_MS / 1000
                )))
            }
            r => r,
        };
        let _ = self.history.append(&HistoryEntry {
            at: now_ms(),
            connection_id: cfg.id.clone(),
            connection_name: cfg.name.clone(),
            database: a.database.clone(),
            sql: sql.trim().to_string(),
            elapsed_ms: started.elapsed().as_millis() as u64,
            ok: res.is_ok(),
            rows: res.as_ref().ok().map(|r| r.rows.len() as u64),
            problem: res
                .as_ref()
                .err()
                .map(|e| diag::Problem::new(e, diag::current_stage(), &self.known_passwords())),
        });
        ok(res?)
    }

    /// Starts an AI question as a job: gathers the database's names (and, when
    /// asked, a few sample values), calls Claude, and returns the answer.
    async fn ai_ask(&self, a: AskArgs) -> Result<Json> {
        if a.question.trim().is_empty() {
            return Err(Error::invalid("Type a question first"));
        }
        let bin = ai::find_claude().ok_or_else(|| {
            Error::Io(
                "Claude Code was not found on this Mac. Install it and sign in with `claude` in a terminal.".into(),
            )
        })?;
        let cfg = self.config(&a.conn_id)?;
        let dialect = cfg.engine.dialect();
        let system = cfg.show_system_schemas;
        let only = cfg.database_scope().filter(|_| !cfg.engine.has_database_level());
        let catalog = self
            .with_meta(
                &a.conn_id,
                &a.database,
                |s| async move { s.catalog(system, only).await },
            )
            .await?;
        let version = self
            .with_meta(&a.conn_id, &a.database, |s| async move {
                s.run("SELECT version()", 1).await
            })
            .await
            .ok()
            .and_then(|r| r.rows.first().and_then(|r| r.first().cloned().flatten()))
            .unwrap_or_default();
        let connections: Vec<String> = self
            .connections
            .load()?
            .iter()
            .map(|c| {
                format!(
                    "{}: {}, database {}",
                    c.name,
                    c.engine.label(),
                    if c.database.is_empty() {
                        "(default)"
                    } else {
                        &c.database
                    }
                )
            })
            .collect();
        let note = self.context_get()?["text"].as_str().unwrap_or_default().to_string();
        let sampler = if a.samples {
            self.connect_ask(&a.conn_id, &a.database).await.ok()
        } else {
            None
        };
        let engine = cfg.engine.label().to_string();
        let database = if a.database.is_empty() {
            cfg.database.clone()
        } else {
            a.database.clone()
        };
        let workdir = self.data_dir.join("ai-work");
        let (conn_id, asked_database) = (a.conn_id.clone(), a.database.clone());
        let id = self.start_job(&conn_id, &asked_database, move |cancel, progress| {
            Box::pin(async move {
                let started = Instant::now();
                let mut samples = HashMap::new();
                if let Some(s) = sampler {
                    samples = collect_samples(s.as_ref(), dialect, &catalog, &cancel, &progress).await;
                    s.close().await;
                }
                cancel.check()?;
                let prompt = ai::build_prompt(&ai::PromptInput {
                    engine: &engine,
                    version: &version,
                    database: &database,
                    catalog: &catalog,
                    samples: &samples,
                    note: &note,
                    connections: &connections,
                    question: &a.question,
                    failed_with: a.failed_with.as_deref(),
                    current_query: a.current_query.as_deref(),
                    current_aggregation: a.current_aggregation.as_deref(),
                });
                let out = ai::run_claude(&bin, &workdir, &prompt, &cancel).await?;
                let answer = ai::parse_answer(&out)?;
                Ok(json!({
                    "answer": answer,
                    "model": ai::MODEL,
                    "tables": catalog.len(),
                    "sampledColumns": samples.len(),
                    "elapsedMs": started.elapsed().as_millis() as u64,
                }))
            })
        });
        ok(json!({ "jobId": id }))
    }

    // ---------------------------------------------------------------- jobs

    /// Runs `fut` in the background as part of the current action (export,
    /// import, Ask question); a failure goes to the diagnostic log.
    fn start_job<F>(&self, conn_id: &str, database: &str, fut: F) -> String
    where
        F: FnOnce(
            CancelFlag,
            Arc<AtomicU64>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Json>> + Send>>,
    {
        let id = uuid::Uuid::new_v4().to_string();
        let cancel = CancelFlag::default();
        let progress = Arc::new(AtomicU64::new(0));
        let trace = Arc::new(Trace::new(diag::current_action(), conn_id, database, now_ms()));
        self.jobs.lock().unwrap().insert(
            id.clone(),
            Job {
                cancel: cancel.clone(),
                progress: progress.clone(),
                finished: None,
                trace: trace.clone(),
            },
        );
        let jobs = self.jobs.clone();
        let job_id = id.clone();
        let log = self.log.clone();
        let cfg = self.config(conn_id).ok();
        let secrets = self.known_passwords();
        let f = fut(cancel, progress);
        tokio::spawn(diag::traced(trace.clone(), async move {
            diag::set_stage(Stage::Run);
            let res = f.await;
            if let Some(entry) = diag::log_entry(&trace, &trace.state(), res.as_ref().err(), cfg.as_ref(), &secrets) {
                let _ = log.append(&entry);
            }
            if let Some(j) = jobs.lock().unwrap().get_mut(&job_id) {
                j.finished = Some(res);
            }
        }));
        id
    }

    fn job_status(&self, id: &str) -> Result<Json> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.get(id).ok_or_else(|| Error::NotFound(format!("job {id}")))?;
        let rows = job.progress.load(Ordering::Relaxed);
        let status = match &job.finished {
            None => JobStatus {
                state: "running",
                rows,
                result: None,
                error: None,
            },
            Some(Ok(v)) => JobStatus {
                state: "done",
                rows,
                result: Some(v.clone()),
                error: None,
            },
            Some(Err(Error::Cancelled)) => JobStatus {
                state: "cancelled",
                rows,
                result: None,
                error: None,
            },
            Some(Err(e)) => JobStatus {
                state: "failed",
                rows,
                result: None,
                error: Some(e.clone()),
            },
        };
        if job.finished.is_some() {
            jobs.remove(id);
        }
        ok(status)
    }

    // ---------------------------------------------------------------- report

    /// Saves the issue report to `reports/` in the data folder and, when
    /// asked, opens it.
    fn report_create(&self, a: ReportArgs) -> Result<Json> {
        let now = now_ms();
        let log = self.log.all()?;
        let history = self.history.list(None, None, 30)?;
        let cache = self.password_cache.lock().unwrap().clone();
        let open_sessions: Vec<String> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, cell)| cell.initialized())
            .map(|(k, _)| k.conn.clone())
            .collect();
        let connections: Vec<diag::ConnectionLine> = self
            .connections
            .load()?
            .into_iter()
            .map(|config| diag::ConnectionLine {
                password: match cache.get(&config.id) {
                    Some(Some(_)) => "stored",
                    Some(None) => "none",
                    None => "not read yet",
                },
                open_sessions: open_sessions.iter().filter(|c| **c == config.id).count(),
                config,
            })
            .collect();
        let name = |id: &str| {
            connections
                .iter()
                .find(|c| c.config.id == id)
                .map(|c| c.config.name.clone())
                .unwrap_or_default()
        };
        let running_now = |t: &Trace, rows: Option<u64>| {
            let st = t.state();
            diag::Running {
                action: t.action.into(),
                connection: name(&t.conn_id),
                database: t.database.clone(),
                stage: st.stage,
                elapsed_ms: t.started.elapsed().as_millis() as u64,
                rows,
                sql: st.sql,
            }
        };
        let mut running: Vec<diag::Running> = self
            .inflight
            .lock()
            .unwrap()
            .values()
            .map(|t| running_now(t, None))
            .collect();
        running.extend(
            self.jobs
                .lock()
                .unwrap()
                .values()
                .filter(|j| j.finished.is_none())
                .map(|j| running_now(&j.trace, Some(j.progress.load(Ordering::Relaxed)))),
        );
        running.sort_by_key(|r| std::cmp::Reverse(r.elapsed_ms));
        let text = diag::render_report(&diag::ReportInput {
            now,
            utc_offset_minutes: a.utc_offset_minutes,
            version: env!("CARGO_PKG_VERSION"),
            data_dir: &self.data_dir,
            log: &log,
            history: &history,
            running: &running,
            connections: &connections,
            window: &a.window,
            secrets: &cache.values().filter_map(|p| p.clone()).collect::<Vec<_>>(),
        });
        let path = self.data_dir.join("reports").join(format!(
            "quietdb-report-{}.txt",
            diag::file_stamp(now, a.utc_offset_minutes)
        ));
        store::write_atomic(&path, text.as_bytes())?;
        let opened = a.open && diag::open_file(&path).is_ok();
        ok(json!({ "path": path, "opened": opened }))
    }

    async fn export_start(&self, a: ExportArgs) -> Result<Json> {
        let cfg = self.config(&a.conn_id)?;
        let dialect = cfg.engine.dialect();
        let sql = match (&a.sql, &a.table) {
            (Some(sql), _) => {
                let spans = sqltext::split(sql, dialect);
                if spans.len() != 1 {
                    return Err(Error::invalid("Export needs exactly one statement"));
                }
                let st = &sql[spans[0].start..spans[0].end];
                if cfg.read_only && sqltext::is_write(st, dialect) {
                    return Err(Error::ReadOnly(format!("Connection \"{}\" is read-only", cfg.name)));
                }
                st.to_string()
            }
            (None, Some(t)) => format!("SELECT * FROM {}", dialect.qualify(&t.schema, &t.table)),
            (None, None) => return Err(Error::invalid("Nothing to export")),
        };
        let mut options = a.options;
        options.dialect = dialect;
        if options.table.is_none() {
            options.table = a.table.as_ref().map(|t| dialect.qualify(&t.schema, &t.table));
        }
        let session = self.dedicated(&a.conn_id, &a.database).await?;
        let path = a.path;
        let id = self.start_job(&a.conn_id, &a.database, move |cancel, progress| {
            Box::pin(async move {
                let n = export::export_to_file(session.as_ref(), &sql, &path, options, &cancel, progress).await?;
                Ok(json!({ "rows": n, "path": path }))
            })
        });
        ok(json!({ "jobId": id }))
    }

    async fn import_start(&self, a: ImportArgs) -> Result<Json> {
        self.writable(&a.conn_id)?;
        let session = self.dedicated(&a.conn_id, &a.database).await?;
        let (table, path, options) = (a.table, a.path, a.options);
        let id = self.start_job(&a.conn_id, &a.database, move |cancel, progress| {
            Box::pin(async move {
                let report = import::import_csv(session.as_ref(), &table, &path, &options, &cancel, progress).await?;
                Ok(serde_json::to_value(report)?)
            })
        });
        ok(json!({ "jobId": id }))
    }
}

/// Up to 60 columns, 6 per table, within 20 seconds; whatever fails is skipped.
/// The count of columns tried is reported through `progress`.
async fn collect_samples(
    session: &dyn DbSession,
    dialect: Dialect,
    catalog: &[crate::model::CatalogEntry],
    cancel: &CancelFlag,
    progress: &AtomicU64,
) -> HashMap<(String, String), Vec<String>> {
    const MAX_COLUMNS: usize = 60;
    const PER_TABLE: usize = 6;
    let deadline = Instant::now() + std::time::Duration::from_secs(20);
    let mut out = HashMap::new();
    let mut tried = 0;
    'tables: for e in catalog.iter().filter(|e| e.kind == crate::model::TableKind::Table) {
        for c in e
            .columns
            .iter()
            .filter(|c| ai::sample_worthy(&c.name, &c.type_name))
            .take(PER_TABLE)
        {
            if tried >= MAX_COLUMNS || cancel.is_cancelled() || Instant::now() >= deadline {
                break 'tables;
            }
            tried += 1;
            progress.store(tried as u64, Ordering::Relaxed);
            let sql = ai::sample_query(dialect, &e.schema, &e.table, &c.name);
            let left = deadline
                .saturating_duration_since(Instant::now())
                .min(std::time::Duration::from_secs(5));
            match tokio::time::timeout(left, session.run(&sql, 5)).await {
                Ok(Ok(r)) => {
                    let values: Vec<String> = r
                        .rows
                        .into_iter()
                        .filter_map(|row| row.into_iter().next().flatten())
                        .collect();
                    if !values.is_empty() {
                        out.insert((format!("{}.{}", e.schema, e.table), c.name.clone()), values);
                    }
                }
                Ok(Err(_)) => {}
                Err(_) => {
                    let _ = session.canceller().cancel().await;
                    break 'tables;
                }
            }
        }
    }
    out
}

fn utf16_to_byte(s: &str, units: usize) -> usize {
    let mut count = 0;
    for (i, c) in s.char_indices() {
        if count >= units {
            return i;
        }
        count += c.len_utf16();
    }
    s.len()
}

fn byte_to_utf16(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().map(char::len_utf16).sum()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskRunArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
    session_id: String,
    sql: String,
    #[serde(default = "default_max_rows")]
    max_rows: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskArgs {
    conn_id: String,
    #[serde(default)]
    database: String,
    question: String,
    /// The error from running the question text as SQL, when it looked like SQL.
    #[serde(default)]
    failed_with: Option<String>,
    #[serde(default)]
    current_query: Option<String>,
    #[serde(default)]
    current_aggregation: Option<String>,
    /// Also send a few sample values of short text columns.
    #[serde(default)]
    samples: bool,
}

#[derive(Deserialize)]
struct ContextArg {
    text: String,
}

#[derive(Deserialize)]
struct IdArg {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionArg {
    session_id: String,
}

#[derive(Deserialize)]
struct StatementAtArgs {
    sql: String,
    cursor: usize,
    dialect: Dialect,
}

#[derive(Deserialize)]
struct FormatArgs {
    options: FormatOptions,
    columns: Vec<ColumnMeta>,
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct ImportPreviewArgs {
    path: PathBuf,
    options: CsvOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportArgs {
    #[serde(default)]
    window: diag::WindowState,
    /// Minutes east of UTC, for the report's times and file name.
    #[serde(default)]
    utc_offset_minutes: i32,
    #[serde(default)]
    open: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryArgs {
    conn_id: Option<String>,
    query: Option<String>,
    limit: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemorySecrets;

    /// Saves a connection to a closed port: scoped listings must answer
    /// without reaching the server.
    async fn app_with(engine: &str, database: &str, show_all: bool) -> (App, String, PathBuf) {
        let dir = std::env::temp_dir().join(format!("quietdb-api-{}", uuid::Uuid::new_v4()));
        let app = App::new(&dir, Arc::new(MemorySecrets::default()));
        let saved = app
            .dispatch(
                "connection_save",
                json!({ "config": { "id": "", "name": "n", "engine": engine, "host": "127.0.0.1", "port": 1,
                        "user": "u", "database": database, "showAllDatabases": show_all }, "password": null }),
            )
            .await
            .unwrap();
        let id = saved["id"].as_str().unwrap().to_string();
        (app, id, dir)
    }

    #[tokio::test]
    async fn listing_disconnects_connections_changed_on_disk() {
        let (app, id, dir) = app_with("postgres", "db", false).await;
        let key = SessionKey {
            conn: id.clone(),
            database: "db".into(),
            purpose: "meta".into(),
        };
        let has_session = |app: &App| app.sessions.lock().unwrap().contains_key(&key);
        app.dispatch("connections_list", json!({})).await.unwrap();
        app.sessions.lock().unwrap().insert(key.clone(), SessionCell::default());

        app.dispatch("connections_list", json!({})).await.unwrap();
        assert!(has_session(&app), "unchanged connections stay connected");

        let store = ConnectionStore::new(&dir);
        let mut all = store.load().unwrap();
        all[0].read_only = true;
        store.save(&all).unwrap();
        let listed = app.dispatch("connections_list", json!({})).await.unwrap();
        assert_eq!(listed[0]["readOnly"], true);
        assert!(!has_session(&app), "an outside edit reconnects with the new settings");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn scoped_postgres_lists_only_its_database() {
        for engine in ["postgres", "cockroach"] {
            let (app, id, dir) = app_with(engine, "shop_db", false).await;
            let r = app.dispatch("databases", json!({ "connId": id })).await.unwrap();
            assert_eq!(r["databases"], json!(["shop_db"]), "{engine}");
            assert_eq!(r["default"], json!("shop_db"));
            std::fs::remove_dir_all(dir).ok();
        }
    }

    #[tokio::test]
    async fn scoped_mysql_lists_only_its_schema() {
        let (app, id, dir) = app_with("mysql", "shop_db", false).await;
        let r = app.dispatch("schemas", json!({ "connId": id })).await.unwrap();
        assert_eq!(r, json!([{ "name": "shop_db", "system": false }]));
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn unscoped_connections_ask_the_server() {
        for (engine, database, show_all) in [("postgres", "db", true), ("postgres", "", false), ("mysql", "db", true)] {
            let (app, id, dir) = app_with(engine, database, show_all).await;
            let cmd = if engine == "mysql" { "schemas" } else { "databases" };
            // Port 1 refuses connections, which proves the server was asked.
            assert!(
                app.dispatch(cmd, json!({ "connId": id })).await.is_err(),
                "{engine} {database} {show_all}"
            );
            std::fs::remove_dir_all(dir).ok();
        }
    }
    #[tokio::test]
    async fn ask_refuses_anything_but_one_read_before_connecting() {
        let (app, id, dir) = app_with("postgres", "db", false).await;
        let ask = |sql: &str| app.dispatch("ask_run", json!({ "connId": id, "sessionId": "ask-1", "sql": sql }));
        for sql in [
            "INSERT INTO t VALUES (1)",
            "select 1; delete from t",
            "WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x",
        ] {
            let e = ask(sql).await.unwrap_err();
            assert_eq!(
                e.kind(),
                if sql.starts_with("select 1;") {
                    "invalid"
                } else {
                    "read_only"
                },
                "{sql}"
            );
        }
        assert_eq!(ask("  ").await.unwrap_err().kind(), "invalid");
        // A read passes the checks and only then fails to reach the closed port.
        assert_eq!(ask("SELECT 1").await.unwrap_err().kind(), "db");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn shop_note_is_copied_once_and_keeps_edits() {
        let (app, _id, dir) = app_with("postgres", "db", false).await;
        let first = app.dispatch("ai_context_get", json!({})).await.unwrap();
        assert_eq!(first["text"], json!(ai::DEFAULT_NOTE));
        assert_eq!(first["edited"], json!(false));
        let saved = app
            .dispatch("ai_context_save", json!({ "text": "# mine\n" }))
            .await
            .unwrap();
        assert_eq!(saved["edited"], json!(true));
        assert_eq!(
            app.dispatch("ai_context_get", json!({})).await.unwrap()["text"],
            json!("# mine\n")
        );
        let reset = app.dispatch("ai_context_reset", json!({})).await.unwrap();
        assert_eq!(reset["text"], json!(ai::DEFAULT_NOTE));
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn an_unedited_note_follows_a_newer_shipped_version_but_an_edited_one_stays() {
        let (app, _id, dir) = app_with("postgres", "db", false).await;
        let note = dir.join("context").join("shop.md");
        let shipped = dir.join("context").join("shop.shipped.md");
        app.dispatch("ai_context_get", json!({})).await.unwrap();
        std::fs::write(&note, "old shipped").unwrap();
        std::fs::write(&shipped, "old shipped").unwrap();
        let got = app.dispatch("ai_context_get", json!({})).await.unwrap();
        assert_eq!(got["text"], json!(ai::DEFAULT_NOTE));

        std::fs::write(&note, "my edit").unwrap();
        std::fs::write(&shipped, "old shipped").unwrap();
        let got = app.dispatch("ai_context_get", json!({})).await.unwrap();
        assert_eq!(got["text"], json!("my edit"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// The person's ask: a log that makes failures easy to diagnose alone. A
    /// console and an explorer listing that cannot reach their server each
    /// leave an entry naming the stage, the cause and the statement, and the
    /// console's failure is in query history with its cause.
    #[tokio::test]
    async fn failures_to_reach_the_server_are_logged_with_stage_and_cause() {
        let (app, id, dir) = app_with("postgres", "", false).await;
        app.dispatch(
            "query_run",
            json!({ "connId": id, "sessionId": "tab1", "sql": "select 1" }),
        )
        .await
        .unwrap_err();
        app.dispatch("schemas", json!({ "connId": id })).await.unwrap_err();

        let history = app.history.list(None, None, 10).unwrap();
        let p = history[0]
            .problem
            .as_ref()
            .expect("the failed run is in history with its problem");
        assert_eq!((p.code.as_str(), p.stage), ("refused", Stage::Connect));
        assert!(p.error.contains("Connection refused"), "{}", p.error);

        let log = app.log.all().unwrap();
        let got: Vec<_> = log
            .iter()
            .map(|e| {
                (
                    e.action.as_str(),
                    e.level.as_str(),
                    e.problem.as_ref().map(|p| p.code.as_str()),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("query", "error", Some("refused")),
                ("list schemas", "error", Some("refused"))
            ]
        );
        assert_eq!(log[0].summary, "query failed while connecting: Connection refused");
        assert_eq!(
            (log[0].connection.as_str(), log[0].server.as_str()),
            ("n", "127.0.0.1:1")
        );
        assert_eq!(log[0].sql.as_deref(), Some("select 1"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A connection test for a host that does not resolve says so, before the
    /// connection is even saved.
    #[tokio::test]
    async fn a_test_of_an_unknown_host_is_logged_as_host_not_found() {
        let dir = std::env::temp_dir().join(format!("quietdb-api-{}", uuid::Uuid::new_v4()));
        let app = App::new(&dir, Arc::new(MemorySecrets::default()));
        let config = json!({ "id": "", "name": "New connection", "engine": "postgres",
            "host": "quietdb-no-such-host.invalid", "port": 5432, "user": "u" });
        app.dispatch("connection_test", json!({ "config": config, "password": "typed" }))
            .await
            .unwrap_err();
        let log = app.log.all().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].action, "test connection");
        assert_eq!(log[0].connection, "New connection");
        let p = log[0].problem.as_ref().unwrap();
        assert_eq!(
            (p.code.as_str(), p.stage),
            ("host_not_found", Stage::Connect),
            "{}",
            p.error
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// Brief: "Report issue" saves the log and the app's state in one file
    /// on this computer, with connection secrets masked.
    #[tokio::test]
    async fn the_issue_report_lists_problems_and_masks_secrets() {
        let dir = std::env::temp_dir().join(format!("quietdb-api-{}", uuid::Uuid::new_v4()));
        let app = App::new(&dir, Arc::new(MemorySecrets::default()));
        let saved = app
            .dispatch(
                "connection_save",
                json!({ "config": { "id": "", "name": "Orders replica", "engine": "postgres", "host": "127.0.0.1",
                        "port": 1, "user": "reader", "database": "orders" }, "password": "pw-4d8f-secret" }),
            )
            .await
            .unwrap();
        let id = saved["id"].as_str().unwrap();
        app.dispatch(
            "query_run",
            json!({ "connId": id, "database": "orders", "sessionId": "tab1",
                    "sql": "ALTER USER reader WITH PASSWORD 'n3w-pa55'" }),
        )
        .await
        .unwrap_err();
        let window = json!({ "tabs": [{ "kind": "console", "title": "Console 1", "connectionId": id,
            "database": "orders", "running": false, "error": "password=pw-4d8f-secret was rejected" }] });
        let r = app
            .dispatch("report_create", json!({ "window": window, "utcOffsetMinutes": 120 }))
            .await
            .unwrap();
        let path = PathBuf::from(r["path"].as_str().unwrap());
        assert_eq!(path.parent(), Some(dir.join("reports").as_path()));
        let text = std::fs::read_to_string(&path).unwrap();
        for secret in ["pw-4d8f-secret", "n3w-pa55"] {
            assert!(!text.contains(secret), "{secret} leaked:\n{text}");
        }
        for want in [
            "query failed while connecting: Connection refused on \"Orders replica\" / orders (127.0.0.1:1)",
            "  Cause:  Connection refused",
            "  Next:   Nothing accepted the connection at this host and port.",
            "  SQL:    ALTER USER reader WITH PASSWORD '***'",
            "\"Orders replica\": PostgreSQL at 127.0.0.1:1, user reader, database orders, SSL Disable, writable, password stored, 0 open sessions",
            "console tab \"Console 1\" on \"Orders replica\" / orders",
            "  Shows error: password=*** was rejected",
        ] {
            assert!(text.contains(want), "missing {want:?} in:\n{text}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn asking_needs_a_question() {
        let (app, id, dir) = app_with("postgres", "db", false).await;
        let e = app
            .dispatch("ai_ask", json!({ "connId": id, "question": "  " }))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "invalid");
        std::fs::remove_dir_all(dir).ok();
    }
}
