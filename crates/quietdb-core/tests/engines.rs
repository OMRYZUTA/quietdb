//! Integration tests against real databases. Each engine runs only when its
//! environment variable is set (see `make test-db`, which starts throwaway
//! containers):
//!
//!   QUIETDB_TEST_PG     host:port:user:password:database
//!   QUIETDB_TEST_MYSQL  host:port:user:password:database
//!   QUIETDB_TEST_CRDB   host:port:user:password:database

use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quietdb_core::App;
use quietdb_core::diag::{LogEntry, Stage};
use quietdb_core::dialect::Dialect;
use quietdb_core::driver::{self, CancelFlag, DbSession};
use quietdb_core::export::export_to_file;
use quietdb_core::format::{Format, FormatOptions};
use quietdb_core::import::{CsvOptions, ImportOptions, OnError, import_csv};
use quietdb_core::model::{ConnectionConfig, Engine, SslMode, TableKind, TableRef, ValueKind};
use quietdb_core::sqlgen::{self, CellChange, RowEdit};
use quietdb_core::store::MemorySecrets;
use serde_json::{Value, json};

struct Target {
    cfg: ConnectionConfig,
    password: String,
    schema: String,
}

fn target(var: &str, engine: Engine, pg_schema: &str) -> Option<Target> {
    let spec = std::env::var(var).ok()?;
    let parts: Vec<&str> = spec.splitn(5, ':').collect();
    assert_eq!(parts.len(), 5, "{var} must be host:port:user:password:database");
    let cfg = ConnectionConfig {
        id: format!("test-{}", uuid::Uuid::new_v4()),
        name: format!("{engine:?} test"),
        engine,
        host: parts[0].into(),
        port: parts[1].parse().unwrap(),
        user: parts[2].into(),
        database: parts[4].into(),
        ssl_mode: SslMode::Disable,
        read_only: false,
        color: None,
        show_system_schemas: false,
        show_all_databases: false,
    };
    let schema = match engine {
        Engine::Mysql => parts[4].to_string(),
        _ => pg_schema.to_string(),
    };
    Some(Target {
        cfg,
        password: parts[3].into(),
        schema,
    })
}

/// Each test uses its own PostgreSQL schema so tests can run in parallel.
fn targets(pg_schema: &str) -> Vec<Target> {
    let all: Vec<Target> = [
        ("QUIETDB_TEST_PG", Engine::Postgres),
        ("QUIETDB_TEST_MYSQL", Engine::Mysql),
        ("QUIETDB_TEST_CRDB", Engine::Cockroach),
    ]
    .into_iter()
    .filter_map(|(v, e)| target(v, e, pg_schema))
    .collect();
    if all.is_empty() {
        eprintln!("no QUIETDB_TEST_* variables set; skipping engine tests");
    }
    all
}

async fn session(t: &Target) -> Arc<dyn DbSession> {
    driver::connect(&t.cfg, Some(&t.password), None).await.expect("connect")
}

/// Creates a fresh schema with `people` (PK), `notes` (no PK), `big` (many rows)
/// and a view.
async fn setup(t: &Target, s: &dyn DbSession, big_rows: u32) {
    let d = s.dialect();
    let q = |n: &str| d.qualify(&t.schema, n);
    if t.cfg.engine != Engine::Mysql {
        s.execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", d.quote_ident(&t.schema)))
            .await
            .unwrap();
        s.execute(&format!("CREATE SCHEMA {}", d.quote_ident(&t.schema)))
            .await
            .unwrap();
    } else {
        for tbl in ["people_v", "people", "notes", "big", "imported"] {
            let kw = if tbl.ends_with("_v") { "VIEW" } else { "TABLE" };
            s.execute(&format!("DROP {kw} IF EXISTS {}", q(tbl))).await.unwrap();
        }
    }
    let (serial, json_t, bool_t) = match t.cfg.engine {
        Engine::Mysql => ("INT AUTO_INCREMENT PRIMARY KEY", "JSON", "BOOLEAN"),
        _ => ("SERIAL PRIMARY KEY", "JSONB", "BOOLEAN"),
    };
    s.execute(&format!(
        "CREATE TABLE {} (id {serial}, name VARCHAR(100) NOT NULL, email VARCHAR(200), active {bool_t} DEFAULT TRUE, profile {json_t}, created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP)",
        q("people")
    ))
    .await
    .unwrap();
    s.execute(&format!("CREATE INDEX people_email_idx ON {} (email)", q("people")))
        .await
        .unwrap();
    s.execute(&format!(
        "INSERT INTO {} (name, email, active, profile) VALUES ('Ann', 'ann@example.com', TRUE, '{{\"tier\": 1}}'), ('Bob', NULL, FALSE, NULL), ('Cé''s', 'c@example.com', TRUE, '[1,2]')",
        q("people")
    ))
    .await
    .unwrap();
    s.execute(&format!("CREATE TABLE {} (body VARCHAR(100))", q("notes")))
        .await
        .unwrap();
    s.execute(&format!("INSERT INTO {} VALUES ('hello')", q("notes")))
        .await
        .unwrap();
    s.execute(&format!(
        "CREATE TABLE {} (id INT PRIMARY KEY, label VARCHAR(50), amount DECIMAL(12,2))",
        q("big")
    ))
    .await
    .unwrap();
    s.execute(&format!(
        "CREATE TABLE {} (id INT PRIMARY KEY, name VARCHAR(50) NOT NULL, score INT)",
        q("imported")
    ))
    .await
    .unwrap();
    s.execute(&format!(
        "CREATE VIEW {} AS SELECT id, name FROM {}",
        q("people_v"),
        q("people")
    ))
    .await
    .unwrap();
    // Fill `big` in chunks.
    let mut start = 0;
    while start < big_rows {
        let end = (start + 5000).min(big_rows);
        let values: Vec<String> = (start..end)
            .map(|i| format!("({i}, 'row {i}', {}.{:02})", i * 3, i % 100))
            .collect();
        s.execute(&format!("INSERT INTO {} VALUES {}", q("big"), values.join(",")))
            .await
            .unwrap();
        start = end;
    }
}

#[tokio::test]
async fn introspection_query_edit_export_import() {
    for t in targets("quietdb_it") {
        let engine = t.cfg.engine;
        eprintln!("== {engine:?}");
        let s = session(&t).await;
        setup(&t, s.as_ref(), 20_000).await;
        let d = s.dialect();
        let q = |n: &str| d.qualify(&t.schema, n);

        // --- introspection
        let schemas = s.schemas().await.unwrap();
        assert!(
            schemas.iter().any(|x| x.name == t.schema && !x.system),
            "{engine:?} schemas: {schemas:?}"
        );
        let tables = s.tables(&t.schema).await.unwrap();
        let names: Vec<&str> = tables.iter().map(|x| x.name.as_str()).collect();
        for n in ["big", "imported", "notes", "people", "people_v"] {
            assert!(names.contains(&n), "{engine:?} missing {n} in {names:?}");
        }
        assert_eq!(
            tables.iter().find(|x| x.name == "people_v").unwrap().kind,
            TableKind::View
        );
        let cols = s.columns(&t.schema, "people").await.unwrap();
        assert_eq!(
            cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["id", "name", "email", "active", "profile", "created_at"],
            "{engine:?}"
        );
        assert_eq!(cols[0].pk_position, Some(1));
        assert!(!cols[1].nullable && cols[2].nullable);
        assert!(
            cols[1].type_name.to_lowercase().contains("var"),
            "{engine:?}: {}",
            cols[1].type_name
        );
        let notes_cols = s.columns(&t.schema, "notes").await.unwrap();
        assert_eq!(notes_cols.len(), 1, "{engine:?} hides implicit row ids: {notes_cols:?}");
        let idx = s.indexes(&t.schema, "people").await.unwrap();
        assert!(idx.iter().any(|i| i.primary), "{engine:?} {idx:?}");
        let email_idx = idx
            .iter()
            .find(|i| i.name == "people_email_idx")
            .unwrap_or_else(|| panic!("{engine:?} {idx:?}"));
        assert!(email_idx.columns.iter().any(|c| c.contains("email")) && !email_idx.unique);
        let catalog = s.catalog(false, None).await.unwrap();
        let people = catalog
            .iter()
            .find(|e| e.schema == t.schema && e.table == "people")
            .expect("people in catalog");
        assert!(people.columns.iter().any(|c| c.name == "email"));
        assert!(!catalog.iter().any(|e| e.schema == "pg_catalog" || e.schema == "mysql"));

        // --- query
        let r = s
            .run(&format!("SELECT * FROM {} ORDER BY id", q("people")), 500)
            .await
            .unwrap();
        assert_eq!(r.rows.len(), 3);
        assert!(!r.truncated);
        assert_eq!(r.columns[0].kind, ValueKind::Number, "{engine:?} {:?}", r.columns[0]);
        assert_eq!(r.rows[2][1].as_deref(), Some("Cé's"));
        assert_eq!(r.rows[1][2], None);
        let active_true = r.rows[0][3].as_deref().unwrap();
        assert!(
            active_true == "true" || active_true == "1",
            "{engine:?} bool shows as {active_true}"
        );
        if engine != Engine::Cockroach || r.columns[0].source.is_some() {
            let src = r.columns[1]
                .source
                .as_ref()
                .unwrap_or_else(|| panic!("{engine:?} has no column origin"));
            assert_eq!(
                (src.schema.as_str(), src.table.as_str(), src.column.as_str()),
                (t.schema.as_str(), "people", "name")
            );
        }

        // truncation keeps the first rows in order and stops the server early
        let started = std::time::Instant::now();
        let r = s
            .run(&format!("SELECT * FROM {} ORDER BY id", q("big")), 100)
            .await
            .unwrap();
        assert_eq!(r.rows.len(), 100);
        assert!(r.truncated);
        assert_eq!(r.rows[99][0].as_deref(), Some("99"));
        eprintln!("   truncated fetch took {:?}", started.elapsed());
        // and the session is still usable afterwards
        let r = s.run("SELECT 1 + 1", 10).await.unwrap();
        assert_eq!(r.rows[0][0].as_deref(), Some("2"));

        // DML reports affected rows
        let r = s
            .run(
                &format!("UPDATE {} SET email = email WHERE name IN ('Ann', 'Bob')", q("people")),
                10,
            )
            .await
            .unwrap();
        assert!(r.columns.is_empty());
        assert_eq!(r.affected, Some(2), "{engine:?}");

        // errors carry the server message
        let e = s.run("SELECT * FROM no_such_table_xyz", 10).await.unwrap_err();
        assert!(
            e.to_string().to_lowercase().contains("no_such_table_xyz"),
            "{engine:?}: {e}"
        );

        // --- edit target resolution
        let r = s
            .run(&format!("SELECT id, name, email FROM {} ORDER BY id", q("people")), 10)
            .await
            .unwrap();
        let hint = TableRef {
            schema: t.schema.clone(),
            table: "people".into(),
        };
        let target = driver::resolve_edit_target(s.as_ref(), &r.columns, Some(&hint))
            .await
            .unwrap();
        assert_eq!(target.key_columns, vec![0]);
        let notes = s.run(&format!("SELECT * FROM {}", q("notes")), 10).await.unwrap();
        let why = driver::resolve_edit_target(
            s.as_ref(),
            &notes.columns,
            Some(&TableRef {
                schema: t.schema.clone(),
                table: "notes".into(),
            }),
        )
        .await
        .unwrap_err();
        assert!(why.contains("no primary key"), "{engine:?}: {why}");
        let view = s.run(&format!("SELECT * FROM {}", q("people_v")), 10).await.unwrap();
        assert!(
            driver::resolve_edit_target(
                s.as_ref(),
                &view.columns,
                Some(&TableRef {
                    schema: t.schema.clone(),
                    table: "people_v".into()
                })
            )
            .await
            .is_err()
        );
        if engine != Engine::Cockroach {
            // without a hint the engine-reported origin is enough
            let joined = s
                .run(&format!("SELECT p.id, p.name FROM {} p ORDER BY p.id", q("people")), 10)
                .await
                .unwrap();
            assert!(
                driver::resolve_edit_target(s.as_ref(), &joined.columns, None)
                    .await
                    .is_ok(),
                "{engine:?}"
            );
            let computed = s.run("SELECT 1 AS x", 10).await.unwrap();
            assert!(
                driver::resolve_edit_target(s.as_ref(), &computed.columns, None)
                    .await
                    .is_err()
            );
        }

        // --- apply edits in a transaction
        let edits = vec![
            RowEdit::Update {
                original: r.rows[0].clone(),
                changes: vec![CellChange {
                    column: 2,
                    value: Some("ann@new.example".into()),
                }],
            },
            RowEdit::Insert {
                values: vec![CellChange {
                    column: 1,
                    value: Some("Dee".into()),
                }],
            },
            RowEdit::Delete {
                original: r.rows[1].clone(),
            },
        ];
        let stmts = sqlgen::generate(d, &target, &edits).unwrap();
        let w = driver::connect(&t.cfg, Some(&t.password), None).await.unwrap();
        let counts = driver::execute_transaction(w.as_ref(), &stmts).await.unwrap();
        assert_eq!(counts, vec![1, 1, 1]);
        let after = s
            .run(&format!("SELECT name, email FROM {} ORDER BY name", q("people")), 10)
            .await
            .unwrap();
        let names: Vec<_> = after.rows.iter().map(|r| r[0].clone().unwrap()).collect();
        assert_eq!(names, vec!["Ann", "Cé's", "Dee"], "{engine:?}");
        assert_eq!(after.rows[0][1].as_deref(), Some("ann@new.example"));

        // a statement that matches no row rolls the whole batch back
        let stale = vec![
            RowEdit::Update {
                original: r.rows[0].clone(),
                changes: vec![CellChange {
                    column: 1,
                    value: Some("Changed".into()),
                }],
            },
            RowEdit::Delete {
                original: r.rows[1].clone(),
            }, // already deleted above
        ];
        let stmts = sqlgen::generate(d, &target, &stale).unwrap();
        let err = driver::execute_transaction(w.as_ref(), &stmts).await.unwrap_err();
        assert!(err.to_string().contains("affected 0 rows"), "{engine:?}: {err}");
        let still = s
            .run(
                &format!(
                    "SELECT name FROM {} WHERE id = {}",
                    q("people"),
                    r.rows[0][0].as_deref().unwrap()
                ),
                10,
            )
            .await
            .unwrap();
        assert_eq!(still.rows[0][0].as_deref(), Some("Ann"), "{engine:?} rolled back");

        // a server error rolls back too
        let bad = vec![
            RowEdit::Update {
                original: r.rows[0].clone(),
                changes: vec![CellChange {
                    column: 1,
                    value: Some("Changed".into()),
                }],
            },
            RowEdit::Update {
                original: r.rows[0].clone(),
                changes: vec![CellChange { column: 1, value: None }],
            }, // NOT NULL
        ];
        let stmts = sqlgen::generate(d, &target, &bad).unwrap();
        assert!(driver::execute_transaction(w.as_ref(), &stmts).await.is_err());
        let still = s
            .run(
                &format!(
                    "SELECT name FROM {} WHERE id = {}",
                    q("people"),
                    r.rows[0][0].as_deref().unwrap()
                ),
                10,
            )
            .await
            .unwrap();
        assert_eq!(
            still.rows[0][0].as_deref(),
            Some("Ann"),
            "{engine:?} rolled back after error"
        );

        // --- streaming export
        let dir = std::env::temp_dir().join(format!("quietdb-it-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for format in [Format::Csv, Format::Json, Format::Sql] {
            let path = dir.join(format!("big.{}", format.extension()));
            let opts = FormatOptions {
                format,
                header: true,
                table: Some(q("big")),
                dialect: d,
            };
            let progress = Arc::new(AtomicU64::new(0));
            let ex = driver::connect(&t.cfg, Some(&t.password), None).await.unwrap();
            let n = export_to_file(
                ex.as_ref(),
                &format!("SELECT * FROM {} ORDER BY id", q("big")),
                &path,
                opts,
                &CancelFlag::default(),
                progress.clone(),
            )
            .await
            .unwrap();
            assert_eq!(n, 20_000);
            assert_eq!(progress.load(std::sync::atomic::Ordering::Relaxed), 20_000);
            let text = std::fs::read_to_string(&path).unwrap();
            match format {
                Format::Csv => {
                    assert_eq!(text.lines().count(), 20_001);
                    assert_eq!(text.lines().nth(1), Some("0,row 0,0.00"));
                }
                Format::Json => {
                    let v: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(v.as_array().unwrap().len(), 20_000);
                    assert_eq!(v[5], json!({"id": 5, "label": "row 5", "amount": 15.05}));
                }
                Format::Sql => {
                    assert_eq!(text.lines().count(), 20_000);
                    assert!(text.lines().next().unwrap().starts_with("INSERT INTO"));
                }
                _ => {}
            }
        }
        // the SQL export loads back
        let sql_text = std::fs::read_to_string(dir.join("big.sql")).unwrap();
        s.execute(&format!("DELETE FROM {}", q("big"))).await.unwrap();
        for line in sql_text.lines().take(50) {
            s.execute(line.trim_end_matches(';')).await.unwrap();
        }
        let r = s.run(&format!("SELECT count(*) FROM {}", q("big")), 1).await.unwrap();
        assert_eq!(r.rows[0][0].as_deref(), Some("50"));

        // cancelling an export leaves no file behind
        s.execute(&format!(
            "INSERT INTO {} SELECT id + 100000, label, amount FROM {}",
            q("big"),
            q("big")
        ))
        .await
        .unwrap();
        let cancel = CancelFlag::default();
        cancel.cancel();
        let path = dir.join("cancelled.csv");
        let ex = driver::connect(&t.cfg, Some(&t.password), None).await.unwrap();
        // Make the result big enough that cancellation is observed mid-stream.
        let cross = format!("SELECT a.id, b.id FROM {} a CROSS JOIN {} b", q("big"), q("big"));
        let res = export_to_file(
            ex.as_ref(),
            &cross,
            &path,
            FormatOptions {
                format: Format::Csv,
                header: true,
                table: None,
                dialect: d,
            },
            &cancel,
            Arc::new(AtomicU64::new(0)),
        )
        .await;
        assert!(
            matches!(res, Err(quietdb_core::Error::Cancelled)),
            "{engine:?}: {res:?}"
        );
        assert!(!path.exists());
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .all(|e| !e.unwrap().file_name().to_string_lossy().contains("partial"))
        );
        // the exporting session survives the cancel
        assert_eq!(ex.run("SELECT 7", 1).await.unwrap().rows[0][0].as_deref(), Some("7"));

        // --- CSV import
        let csv = dir.join("people.csv");
        std::fs::write(&csv, "ident,full name,points\n1,Ann,10\n2,Bob,\n3,\"Smith, Jo\",30\n").unwrap();
        let imp = driver::connect(&t.cfg, Some(&t.password), None).await.unwrap();
        let options = ImportOptions {
            csv: CsvOptions {
                delimiter: ',',
                has_header: true,
            },
            mapping: vec![Some("id".into()), Some("name".into()), Some("score".into())],
            empty_as_null: true,
            on_error: OnError::Abort,
            batch_size: 2,
        };
        let target_tbl = TableRef {
            schema: t.schema.clone(),
            table: "imported".into(),
        };
        let rep = import_csv(
            imp.as_ref(),
            &target_tbl,
            &csv,
            &options,
            &CancelFlag::default(),
            Arc::new(AtomicU64::new(0)),
        )
        .await
        .unwrap();
        assert_eq!(
            (rep.rows_read, rep.rows_loaded, rep.committed),
            (3, 3, true),
            "{engine:?} {rep:?}"
        );
        let r = s
            .run(
                &format!("SELECT id, name, score FROM {} ORDER BY id", q("imported")),
                10,
            )
            .await
            .unwrap();
        assert_eq!(r.rows[1], vec![Some("2".into()), Some("Bob".into()), None]);
        assert_eq!(r.rows[2][1].as_deref(), Some("Smith, Jo"));

        // bad rows: abort rolls everything back and names the line
        let bad = dir.join("bad.csv");
        std::fs::write(&bad, "id,name,score\n10,Ok,1\n11,,2\n12,Fine,x\n13,Last,4\n").unwrap();
        let mut strict = options.clone();
        strict.empty_as_null = true; // empty name -> NULL violates NOT NULL
        let rep = import_csv(
            imp.as_ref(),
            &target_tbl,
            &bad,
            &strict,
            &CancelFlag::default(),
            Arc::new(AtomicU64::new(0)),
        )
        .await
        .unwrap();
        assert!(!rep.committed);
        assert_eq!(rep.rows_loaded, 0);
        assert_eq!(rep.errors[0].line, 3, "{engine:?} {rep:?}");
        let r = s
            .run(&format!("SELECT count(*) FROM {}", q("imported")), 1)
            .await
            .unwrap();
        assert_eq!(r.rows[0][0].as_deref(), Some("3"));

        // skip mode loads the good rows and reports the bad ones
        let mut lenient = options.clone();
        lenient.on_error = OnError::Skip;
        let rep = import_csv(
            imp.as_ref(),
            &target_tbl,
            &bad,
            &lenient,
            &CancelFlag::default(),
            Arc::new(AtomicU64::new(0)),
        )
        .await
        .unwrap();
        assert!(rep.committed);
        let bad_lines: Vec<u64> = rep.errors.iter().map(|e| e.line).collect();
        if engine == Engine::Mysql {
            // MySQL strict mode rejects 'x' for INT as well.
            assert_eq!(bad_lines, vec![3, 4], "{engine:?} {rep:?}");
            assert_eq!(rep.rows_loaded, 2);
        } else {
            assert_eq!(bad_lines, vec![3, 4], "{engine:?} {rep:?}");
            assert_eq!(rep.rows_loaded, 2);
        }
        let r = s
            .run(&format!("SELECT count(*) FROM {}", q("imported")), 1)
            .await
            .unwrap();
        assert_eq!(r.rows[0][0].as_deref(), Some("5"));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[tokio::test]
async fn read_only_connections_refuse_writes() {
    for t in targets("quietdb_ro") {
        let engine = t.cfg.engine;
        let rw = session(&t).await;
        let d = rw.dialect();
        let tbl = d.qualify(&t.schema, "ro_probe");
        if engine != Engine::Mysql {
            rw.execute(&format!("CREATE SCHEMA IF NOT EXISTS {}", d.quote_ident(&t.schema)))
                .await
                .unwrap();
        }
        rw.execute(&format!("DROP TABLE IF EXISTS {tbl}")).await.unwrap();
        rw.execute(&format!("CREATE TABLE {tbl} (id INT PRIMARY KEY)"))
            .await
            .unwrap();

        // Server-enforced: the session itself is read-only.
        let mut cfg = t.cfg.clone();
        cfg.read_only = true;
        let ro = driver::connect(&cfg, Some(&t.password), None).await.unwrap();
        assert!(ro.run(&format!("SELECT * FROM {tbl}"), 10).await.is_ok());
        let e = ro.execute(&format!("INSERT INTO {tbl} VALUES (1)")).await.unwrap_err();
        assert!(e.to_string().to_lowercase().contains("read"), "{engine:?}: {e}");

        // App-enforced: writes never reach the server, edits and imports refuse.
        let dir = std::env::temp_dir().join(format!("quietdb-ro-{}", uuid::Uuid::new_v4()));
        let app = App::new(&dir, Arc::new(MemorySecrets::default()));
        let saved = app
            .dispatch("connection_save", json!({ "config": cfg, "password": t.password }))
            .await
            .unwrap();
        let id = saved["id"].as_str().unwrap().to_string();
        let e = app
            .dispatch(
                "query_run",
                json!({ "connId": id, "sessionId": "tab1", "sql": format!("select 1; delete from {tbl}") }),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "read_only", "{engine:?}: {e}");
        let out = app
            .dispatch(
                "query_run",
                json!({ "connId": id, "sessionId": "tab1", "sql": format!("select * from {tbl}") }),
            )
            .await
            .unwrap();
        assert!(
            out["results"][0]["notEditableReason"]
                .as_str()
                .unwrap()
                .contains("read-only")
        );
        let target =
            json!({ "table": { "schema": t.schema, "table": "ro_probe" }, "keyColumns": [0], "columnTargets": ["id"] });
        let e = app
            .dispatch("edits_apply", json!({ "connId": id, "target": target, "edits": [{ "kind": "insert", "values": [{ "column": 0, "value": "1" }] }] }))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "read_only");
        let e = app
            .dispatch(
                "import_start",
                json!({ "connId": id, "table": { "schema": t.schema, "table": "ro_probe" }, "path": "/dev/null", "options": { "mapping": ["id"] } }),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind(), "read_only");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[tokio::test]
async fn database_scope_limits_listings() {
    for t in targets("quietdb_scope") {
        let engine = t.cfg.engine;
        // A second database (MySQL: schema) with a table, outside the scope.
        let s = session(&t).await;
        let other = "quietdb_scope_other";
        match engine {
            Engine::Mysql => {
                s.execute(&format!("CREATE DATABASE IF NOT EXISTS {other}"))
                    .await
                    .unwrap();
                s.execute(&format!(
                    "CREATE TABLE IF NOT EXISTS {other}.outside (id INT PRIMARY KEY)"
                ))
                .await
                .unwrap();
            }
            _ => {
                // CREATE DATABASE IF NOT EXISTS is CockroachDB only.
                let exists = s
                    .run(&format!("SELECT 1 FROM pg_database WHERE datname = '{other}'"), 1)
                    .await
                    .unwrap();
                if exists.rows.is_empty() {
                    s.execute(&format!("CREATE DATABASE {other}")).await.unwrap();
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("quietdb-scope-{}", uuid::Uuid::new_v4()));
        let app = App::new(&dir, Arc::new(MemorySecrets::default()));
        let mut cfg = t.cfg.clone();
        cfg.id = String::new();
        let saved = app
            .dispatch("connection_save", json!({ "config": cfg, "password": t.password }))
            .await
            .unwrap();
        let id = saved["id"].as_str().unwrap().to_string();
        let names = |v: &Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(String::from)
                        .unwrap_or_else(|| x["name"].as_str().unwrap().to_string())
                })
                .collect()
        };
        let catalog_schemas = |v: &Value| -> Vec<String> {
            let mut s: Vec<String> = v
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["schema"].as_str().unwrap().to_string())
                .collect();
            s.dedup();
            s
        };

        // Scoped (the default when a database is set).
        if engine == Engine::Mysql {
            let schemas = app.dispatch("schemas", json!({ "connId": id })).await.unwrap();
            assert_eq!(names(&schemas), vec![t.cfg.database.clone()]);
            let cat = app.dispatch("catalog", json!({ "connId": id })).await.unwrap();
            assert_eq!(catalog_schemas(&cat), vec![t.cfg.database.clone()]);
        } else {
            let dbs = app.dispatch("databases", json!({ "connId": id })).await.unwrap();
            assert_eq!(names(&dbs["databases"]), vec![t.cfg.database.clone()], "{engine:?}");
        }

        // Show all databases.
        let mut all = saved.clone();
        all["showAllDatabases"] = json!(true);
        app.dispatch("connection_save", json!({ "config": all })).await.unwrap();
        if engine == Engine::Mysql {
            let schemas = names(&app.dispatch("schemas", json!({ "connId": id })).await.unwrap());
            assert!(
                schemas.contains(&t.cfg.database) && schemas.iter().any(|s| s == other),
                "{schemas:?}"
            );
            let cat = catalog_schemas(&app.dispatch("catalog", json!({ "connId": id })).await.unwrap());
            assert!(cat.iter().any(|s| s == other), "{cat:?}");
        } else {
            let dbs = app.dispatch("databases", json!({ "connId": id })).await.unwrap();
            let dbs = names(&dbs["databases"]);
            assert!(
                dbs.contains(&t.cfg.database) && dbs.iter().any(|d| d == other),
                "{engine:?} {dbs:?}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[tokio::test]
async fn api_round_trip() {
    for t in targets("quietdb_api") {
        let engine = t.cfg.engine;
        let dir = std::env::temp_dir().join(format!("quietdb-api-{}", uuid::Uuid::new_v4()));
        let app = App::new(&dir, Arc::new(MemorySecrets::default()));
        let mut cfg = t.cfg.clone();
        cfg.id = String::new();
        let saved = app
            .dispatch("connection_save", json!({ "config": cfg, "password": t.password }))
            .await
            .unwrap();
        let id = saved["id"].as_str().unwrap().to_string();
        let test = app
            .dispatch("connection_test", json!({ "config": saved }))
            .await
            .unwrap();
        assert!(!test["version"].as_str().unwrap().is_empty(), "{engine:?}");

        let s = session(&t).await;
        let d = s.dialect();
        if engine != Engine::Mysql {
            s.execute(&format!("CREATE SCHEMA IF NOT EXISTS {}", d.quote_ident(&t.schema)))
                .await
                .unwrap();
        }
        let tbl = d.qualify(&t.schema, "api_items");
        s.execute(&format!("DROP TABLE IF EXISTS {tbl}")).await.unwrap();
        s.execute(&format!("CREATE TABLE {tbl} (id INT PRIMARY KEY, label VARCHAR(20))"))
            .await
            .unwrap();
        s.execute(&format!("INSERT INTO {tbl} VALUES (1, 'one'), (2, 'two')"))
            .await
            .unwrap();

        // run two statements; the second result is editable
        let out = app
            .dispatch("query_run", json!({ "connId": id, "sessionId": "t", "sql": format!("select 1;\nselect * from {tbl} order by id"), "maxRows": 1 }))
            .await
            .unwrap();
        let res = out["results"].as_array().unwrap();
        assert_eq!(res.len(), 2);
        assert_eq!(res[1]["rows"].as_array().unwrap().len(), 1);
        assert_eq!(res[1]["truncated"], json!(true));
        let target = res[1]["editTarget"].clone();
        assert!(target.is_object(), "{engine:?}: {}", res[1]);

        // preview then apply
        let edits =
            json!([{ "kind": "update", "original": ["1", "one"], "changes": [{ "column": 1, "value": "uno" }] }]);
        let preview = app
            .dispatch(
                "edits_preview",
                json!({ "connId": id, "target": target, "edits": edits }),
            )
            .await
            .unwrap();
        assert!(preview[0]["sql"].as_str().unwrap().starts_with("UPDATE"));
        let counts = app
            .dispatch("edits_apply", json!({ "connId": id, "target": target, "edits": edits }))
            .await
            .unwrap();
        assert_eq!(counts, json!([1]));

        // a failing statement reports its index and keeps earlier results
        let out = app
            .dispatch(
                "query_run",
                json!({ "connId": id, "sessionId": "t", "sql": "select 1; select nope_col_x; select 3" }),
            )
            .await
            .unwrap();
        assert_eq!(out["results"].as_array().unwrap().len(), 1);
        assert_eq!(out["errorIndex"], json!(1));

        // transactions persist across runs on the same editor session
        app.dispatch("query_run", json!({ "connId": id, "sessionId": "t", "sql": format!("BEGIN; UPDATE {tbl} SET label = 'tx' WHERE id = 2") })).await.unwrap();
        let inside = app
            .dispatch(
                "query_run",
                json!({ "connId": id, "sessionId": "t", "sql": format!("select label from {tbl} where id = 2") }),
            )
            .await
            .unwrap();
        assert_eq!(inside["results"][0]["rows"][0][0], json!("tx"));
        if engine != Engine::Cockroach {
            // CockroachDB blocks readers on uncommitted writes instead of
            // returning the old version, so only check isolation elsewhere.
            let other = app.dispatch("query_run", json!({ "connId": id, "sessionId": "other", "sql": format!("select label from {tbl} where id = 2") })).await.unwrap();
            assert_eq!(
                other["results"][0]["rows"][0][0],
                json!("two"),
                "{engine:?} sees uncommitted data"
            );
        }
        app.dispatch(
            "query_run",
            json!({ "connId": id, "sessionId": "t", "sql": "ROLLBACK" }),
        )
        .await
        .unwrap();
        let after = app
            .dispatch(
                "query_run",
                json!({ "connId": id, "sessionId": "t", "sql": format!("select label from {tbl} where id = 2") }),
            )
            .await
            .unwrap();
        assert_eq!(after["results"][0]["rows"][0][0], json!("two"));

        // cancel a long query from another task
        let app = Arc::new(app);
        let sleeper = match engine {
            Engine::Mysql => "SELECT SLEEP(20)".to_string(),
            Engine::Postgres => "SELECT pg_sleep(20)".to_string(),
            Engine::Cockroach => "SELECT count(*) FROM generate_series(1, 2000000000)".to_string(),
        };
        let a2 = app.clone();
        let id2 = id.clone();
        let h = tokio::spawn(async move {
            a2.dispatch(
                "query_run",
                json!({ "connId": id2, "sessionId": "slow", "sql": sleeper }),
            )
            .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let started = std::time::Instant::now();
        app.dispatch("query_cancel", json!({ "sessionId": "slow" }))
            .await
            .unwrap();
        let out = h.await.unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "{engine:?} cancel took {:?}",
            started.elapsed()
        );
        match out {
            Ok(v) => {
                // MySQL SLEEP() returns 1 when interrupted instead of failing.
                let cancelled = v["error"]["kind"] == json!("cancelled") || v["results"][0]["rows"][0][0] == json!("1");
                assert!(cancelled, "{engine:?}: {v}");
            }
            Err(e) => panic!("{engine:?}: {e}"),
        }

        // catalog + statement_at
        let cat = app.dispatch("catalog", json!({ "connId": id })).await.unwrap();
        assert!(cat.as_array().unwrap().iter().any(|e| e["table"] == json!("api_items")));
        let sql = "select 'é'; select 2";
        let span = app
            .dispatch(
                "statement_at",
                json!({ "sql": sql, "cursor": 13, "dialect": match d { Dialect::Mysql => "mysql", _ => "postgres" } }),
            )
            .await
            .unwrap();
        assert_eq!(span, json!({ "from": 12, "to": 20 }));

        // export job
        let path = dir.join("items.csv");
        let job = app
            .dispatch("export_start", json!({ "connId": id, "table": { "schema": t.schema, "table": "api_items" }, "path": path, "options": { "format": "csv" } }))
            .await
            .unwrap();
        let job_id = job["jobId"].as_str().unwrap().to_string();
        let status = loop {
            let st = app.dispatch("job_status", json!({ "id": job_id })).await.unwrap();
            if st["state"] != json!("running") {
                break st;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        assert_eq!(status["state"], json!("done"), "{status}");
        // Table exports stream in the table's natural order.
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.remove(0), "id,label");
        lines.sort();
        assert_eq!(lines, vec!["1,uno", "2,two"]);

        // history recorded the runs, newest first
        let hist = app.dispatch("history_list", json!({ "connId": id })).await.unwrap();
        assert!(hist.as_array().unwrap().len() >= 5);
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// The Ask tab's own session (plan LEAN-3): read-only whatever the connection
/// says, a 30-second statement limit, and only statements that read.
#[tokio::test]
async fn ask_runs_read_only_with_a_thirty_second_limit() {
    for t in targets("quietdb_ask") {
        let engine = t.cfg.engine;
        let rw = session(&t).await;
        let d = rw.dialect();
        let tbl = d.qualify(&t.schema, "ask_probe");
        if engine != Engine::Mysql {
            rw.execute(&format!("CREATE SCHEMA IF NOT EXISTS {}", d.quote_ident(&t.schema)))
                .await
                .unwrap();
        }
        rw.execute(&format!("DROP TABLE IF EXISTS {tbl}")).await.unwrap();
        rw.execute(&format!("CREATE TABLE {tbl} (id INT PRIMARY KEY)"))
            .await
            .unwrap();
        rw.execute(&format!("INSERT INTO {tbl} VALUES (1)")).await.unwrap();

        // A writable connection: the Ask tab must not inherit that.
        let dir = std::env::temp_dir().join(format!("quietdb-ask-{}", uuid::Uuid::new_v4()));
        let app = App::new(&dir, Arc::new(MemorySecrets::default()));
        let mut cfg = t.cfg.clone();
        cfg.id = String::new();
        cfg.read_only = false;
        let saved = app
            .dispatch("connection_save", json!({ "config": cfg, "password": t.password }))
            .await
            .unwrap();
        let id = saved["id"].as_str().unwrap().to_string();
        let ask = |sql: String| {
            let (app, id) = (&app, id.clone());
            async move {
                app.dispatch("ask_run", json!({ "connId": id, "sessionId": "ask-1", "sql": sql }))
                    .await
            }
        };

        let out = ask(format!("SELECT * FROM {tbl}")).await.unwrap();
        assert_eq!(out["rows"], json!([["1"]]), "{engine:?}");

        let e = ask(format!("DELETE FROM {tbl}")).await.unwrap_err();
        assert_eq!(e.kind(), "read_only", "{engine:?}: {e}");
        let e = ask(format!("SELECT 1; SELECT * FROM {tbl}")).await.unwrap_err();
        assert_eq!(e.kind(), "invalid", "{engine:?}: {e}");
        assert_eq!(rw.run(&format!("SELECT id FROM {tbl}"), 5).await.unwrap().rows.len(), 1);

        let limit = match engine {
            Engine::Mysql => "SELECT @@SESSION.MAX_EXECUTION_TIME",
            _ => "SHOW statement_timeout",
        };
        let out = ask(limit.into()).await.unwrap();
        let shown = out["rows"][0][0].as_str().unwrap().to_string();
        assert!(
            ["30s", "30000", "30000ms"].contains(&shown.as_str()),
            "{engine:?}: {shown}"
        );

        if engine == Engine::Postgres {
            // The session, not just the keyword check, refuses writes.
            let e = ask("SELECT nextval('quietdb_ask_seq')".into()).await.unwrap_err();
            assert!(
                e.to_string().contains("read-only") || e.to_string().contains("does not exist"),
                "{e}"
            );
            let started = std::time::Instant::now();
            let e = ask("SELECT pg_sleep(40)".into()).await.unwrap_err();
            assert!(e.to_string().contains("30 seconds"), "{e}");
            assert!(started.elapsed().as_secs() < 35);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// A TCP proxy in front of a test database that resets connections on
/// command, the way a tunnel does while it recovers.
struct ResetProxy {
    port: u16,
    accepted: Arc<AtomicUsize>,
    reset_next: Arc<AtomicUsize>,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

/// With a zero linger the close sends a reset instead of an orderly close, so
/// the client reads "connection reset by peer" as it did through the tunnel.
/// macOS refuses the option on a socket the client already closed, which
/// needs no reset.
fn abort(s: &TcpStream) {
    let _ = socket2::SockRef::from(s).set_linger(Some(Duration::ZERO));
}

impl ResetProxy {
    fn start(host: &str, port: u16) -> ResetProxy {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = ResetProxy {
            port: listener.local_addr().unwrap().port(),
            accepted: Arc::default(),
            reset_next: Arc::default(),
            open: Arc::default(),
        };
        let (accepted, reset_next, open) = (proxy.accepted.clone(), proxy.reset_next.clone(), proxy.open.clone());
        let upstream = format!("{host}:{port}");
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                accepted.fetch_add(1, SeqCst);
                if reset_next.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
                    // The tunnel reset connections it had already accepted, so
                    // wait until the client is talking (PostgreSQL speaks
                    // first) or waiting for the server's greeting (MySQL).
                    let _ = client.set_read_timeout(Some(Duration::from_millis(200)));
                    let _ = client.peek(&mut [0; 1]);
                    abort(&client);
                    continue;
                }
                let server = TcpStream::connect(&upstream).unwrap();
                open.lock()
                    .unwrap()
                    .extend([client.try_clone().unwrap(), server.try_clone().unwrap()]);
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, client),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        proxy
    }

    /// Resets the next `n` new connections once they are open.
    fn reset_next(&self, n: usize) {
        self.reset_next.store(n, SeqCst);
    }

    /// Resets every connection open through the proxy. The copying threads
    /// hold their own handles to each socket, so a shutdown is what ends them;
    /// the zero linger turns the final close into a reset.
    fn drop_open(&self) {
        for s in self.open.lock().unwrap().drain(..) {
            abort(&s);
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.load(SeqCst)
    }
}

/// Saves `t` behind `proxy` in a fresh app and returns the app, its data
/// folder and the connection id.
async fn app_behind(t: &Target, proxy: &ResetProxy) -> (App, std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("quietdb-reset-{}", uuid::Uuid::new_v4()));
    let app = App::new(&dir, Arc::new(MemorySecrets::default()));
    let mut cfg = t.cfg.clone();
    cfg.id = String::new();
    cfg.host = "127.0.0.1".into();
    cfg.port = proxy.port;
    let saved = app
        .dispatch("connection_save", json!({ "config": cfg, "password": t.password }))
        .await
        .unwrap();
    let id = saved["id"].as_str().unwrap().to_string();
    (app, dir, id)
}

/// Reported bug: Ask on a CockroachDB reached through a tunnel failed
/// with "error communicating with the server: Connection reset by peer" after
/// the tunnel reset its connections for a moment. Both steps of Ask - reading
/// the catalog and running the query - must open a fresh connection and carry
/// on.
#[tokio::test]
async fn ask_carries_on_when_a_tunnel_resets_connections() {
    for t in targets("quietdb_reset") {
        let engine = t.cfg.engine;
        let proxy = ResetProxy::start(&t.cfg.host, t.cfg.port);
        let (app, dir, id) = app_behind(&t, &proxy).await;
        let catalog = || app.dispatch("catalog", json!({ "connId": id }));
        let ask = || {
            app.dispatch(
                "ask_run",
                json!({ "connId": id, "sessionId": "ask-1", "sql": "SELECT 1" }),
            )
        };
        catalog().await.unwrap();
        ask().await.unwrap();

        // The open connections go, and so does the first new one.
        proxy.drop_open();
        proxy.reset_next(1);
        let cat = catalog().await.unwrap_or_else(|e| panic!("{engine:?}: {e}"));
        assert!(cat.is_array(), "{engine:?}: {cat}");
        proxy.reset_next(1);
        let out = ask().await.unwrap_or_else(|e| panic!("{engine:?}: {e}"));
        assert_eq!(out["rows"], json!([["1"]]), "{engine:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// When every new connection is reset, Ask stops after a few tries and says
/// which connection it lost, instead of the driver's bare reset message.
#[tokio::test]
async fn ask_names_the_connection_when_it_keeps_being_reset() {
    for t in targets("quietdb_reset") {
        let engine = t.cfg.engine;
        let proxy = ResetProxy::start(&t.cfg.host, t.cfg.port);
        let (app, dir, id) = app_behind(&t, &proxy).await;
        proxy.reset_next(usize::MAX);
        let e = app.dispatch("catalog", json!({ "connId": id })).await.unwrap_err();
        let shown = e.to_string();
        assert!(shown.contains(&format!("\"{}\"", t.cfg.name)), "{engine:?}: {shown}");
        assert!(shown.contains("Check the network or tunnel"), "{engine:?}: {shown}");
        assert!(proxy.accepted() > 1, "{engine:?}: tried {} times", proxy.accepted());
        std::fs::remove_dir_all(&dir).ok();
    }
}

fn read_log(dir: &std::path::Path) -> Vec<LogEntry> {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// Saves `cfg` in a fresh app and returns the app, its data folder and the
/// connection id.
async fn app_with(cfg: &ConnectionConfig, password: &str) -> (App, std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("quietdb-diag-{}", uuid::Uuid::new_v4()));
    let app = App::new(&dir, Arc::new(MemorySecrets::default()));
    let mut cfg = cfg.clone();
    cfg.id = String::new();
    let saved = app
        .dispatch("connection_save", json!({ "config": cfg, "password": password }))
        .await
        .unwrap();
    let id = saved["id"].as_str().unwrap().to_string();
    (app, dir, id)
}

/// The person's ask: the log says why things failed, in words they can act
/// on. Real server errors for a typo, a missing table and a missing database
/// get their own causes, and no result row reaches the issue report.
#[tokio::test]
async fn the_log_names_the_cause_of_real_server_errors() {
    for t in targets("quietdb_diag") {
        let engine = t.cfg.engine;
        let s = session(&t).await;
        let d = s.dialect();
        // Its own table: on MySQL every test shares one database, and `setup`
        // belongs to the test that runs beside this one.
        let people = d.qualify(&t.schema, "diag_people");
        if engine != Engine::Mysql {
            let schema = d.quote_ident(&t.schema);
            s.execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
                .await
                .unwrap();
            s.execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        }
        s.execute(&format!("DROP TABLE IF EXISTS {people}")).await.unwrap();
        s.execute(&format!(
            "CREATE TABLE {people} (id INT PRIMARY KEY, email VARCHAR(200))"
        ))
        .await
        .unwrap();
        s.execute(&format!("INSERT INTO {people} VALUES (1, 'ann@example.com')"))
            .await
            .unwrap();
        let (app, dir, id) = app_with(&t.cfg, &t.password).await;
        let run = |sql: String| app.dispatch("query_run", json!({ "connId": id, "sessionId": "tab1", "sql": sql }));
        let missing = d.qualify(&t.schema, "no_such_table");
        for (sql, code) in [
            ("SELEC 1".to_string(), "sql_syntax"),
            (format!("SELECT * FROM {missing}"), "sql_missing_object"),
        ] {
            let out = run(sql.clone()).await.unwrap();
            assert!(out["error"].is_object(), "{engine:?} {sql}: {out}");
            let history = app.dispatch("history_list", json!({ "limit": 1 })).await.unwrap();
            assert_eq!(history[0]["problem"]["code"], code, "{engine:?} {sql}: {history}");
            assert_eq!(history[0]["problem"]["stage"], "run", "{engine:?} {sql}");
        }
        let rows = run(format!("SELECT email FROM {people} WHERE email IS NOT NULL"))
            .await
            .unwrap();
        assert_eq!(rows["results"][0]["rows"][0][0], "ann@example.com", "{engine:?}");

        let log = read_log(&dir);
        // The successful run also leaves an info entry: reading the result's
        // primary key opened the explorer's connection.
        let got: Vec<_> = log
            .iter()
            .filter(|e| !e.ok)
            .map(|e| (e.level.as_str(), e.problem.as_ref().map(|p| p.code.as_str())))
            .collect();
        assert_eq!(
            got,
            vec![("error", Some("sql_syntax")), ("error", Some("sql_missing_object"))],
            "{engine:?}: {log:?}"
        );
        // The first run opened the tab's connection; it is timed on its entry.
        assert!(log[0].connect_ms.is_some(), "{engine:?}: {:?}", log[0]);

        let r = app
            .dispatch("report_create", json!({ "utcOffsetMinutes": 0 }))
            .await
            .unwrap();
        let text = std::fs::read_to_string(r["path"].as_str().unwrap()).unwrap();
        assert!(text.contains("Cause:  SQL syntax error"), "{engine:?}:\n{text}");
        assert!(
            text.contains("Cause:  Table or column not found"),
            "{engine:?}:\n{text}"
        );
        assert!(!text.contains("ann@example.com"), "{engine:?} leaked a row:\n{text}");
        std::fs::remove_dir_all(&dir).ok();

        // CockroachDB accepts a connection to a database that does not exist.
        if engine != Engine::Cockroach {
            let mut cfg = t.cfg.clone();
            cfg.database = "quietdb_no_such_db".into();
            let (app, dir, id) = app_with(&cfg, &t.password).await;
            app.dispatch(
                "query_run",
                json!({ "connId": id, "sessionId": "tab1", "sql": "SELECT 1" }),
            )
            .await
            .unwrap_err();
            let log = read_log(&dir);
            let p = log[0].problem.as_ref().unwrap();
            assert_eq!(
                (p.code.as_str(), p.stage),
                ("no_database", Stage::Connect),
                "{engine:?}: {}",
                p.error
            );
            std::fs::remove_dir_all(&dir).ok();
        }
        if !t.password.is_empty() {
            let (app, dir, id) = app_with(&t.cfg, "not-the-password").await;
            app.dispatch(
                "query_run",
                json!({ "connId": id, "sessionId": "tab1", "sql": "SELECT 1" }),
            )
            .await
            .unwrap_err();
            let log = read_log(&dir);
            let p = log[0].problem.as_ref().unwrap();
            assert_eq!(p.code, "auth", "{engine:?}: {}", p.error);
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}

/// A query that does not come back still shows in the issue report, with
/// how long it has been running, so a hang can be told from a slow server.
#[tokio::test]
async fn the_issue_report_shows_a_query_still_running() {
    for t in targets("quietdb_diag_hang") {
        let engine = t.cfg.engine;
        let (app, dir, id) = app_with(&t.cfg, &t.password).await;
        let sleep = match engine {
            Engine::Mysql => "SELECT SLEEP(2)",
            _ => "SELECT pg_sleep(2)",
        };
        let run = app.dispatch("query_run", json!({ "connId": id, "sessionId": "tab1", "sql": sleep }));
        let report = async {
            tokio::time::sleep(Duration::from_millis(800)).await;
            app.dispatch("report_create", json!({ "utcOffsetMinutes": 0 })).await
        };
        let (ran, report) = tokio::join!(run, report);
        ran.unwrap();
        let text = std::fs::read_to_string(report.unwrap()["path"].as_str().unwrap()).unwrap();
        let running = text
            .split("Running now\n-----------\n")
            .nth(1)
            .and_then(|rest| rest.split("\n\n").next())
            .unwrap_or_default();
        assert!(
            running.starts_with(&format!("query on \"{}\": running for ", t.cfg.name)),
            "{engine:?}:\n{text}"
        );
        assert!(running.contains(", while running"), "{engine:?}: {running}");
        assert!(running.contains(&format!("SQL:    {sleep}")), "{engine:?}: {running}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// Connections a tunnel drops are counted on the log entry: a warning when
/// the action recovers, an error naming the lost connection when it gives up.
#[tokio::test]
async fn lost_connections_are_logged() {
    for t in targets("quietdb_reset") {
        let engine = t.cfg.engine;
        let proxy = ResetProxy::start(&t.cfg.host, t.cfg.port);
        let (app, dir, id) = app_behind(&t, &proxy).await;
        let catalog = || app.dispatch("catalog", json!({ "connId": id }));
        catalog().await.unwrap();
        proxy.drop_open();
        proxy.reset_next(1);
        catalog().await.unwrap_or_else(|e| panic!("{engine:?}: {e}"));
        let log = read_log(&dir);
        let recovered = log.last().unwrap();
        assert_eq!(
            (recovered.level.as_str(), recovered.ok, recovered.lost_connections),
            ("warn", true, 2),
            "{engine:?}: {recovered:?}"
        );
        assert_eq!(
            recovered.summary,
            "load table and column names succeeded after 2 lost connections"
        );

        proxy.drop_open();
        proxy.reset_next(usize::MAX);
        catalog().await.unwrap_err();
        let log = read_log(&dir);
        let gave_up = log.last().unwrap();
        assert_eq!(
            gave_up.problem.as_ref().map(|p| p.code.as_str()),
            Some("connection_lost")
        );
        assert_eq!(gave_up.lost_connections, 3, "{engine:?}: {gave_up:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
