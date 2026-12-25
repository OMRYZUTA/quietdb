//! Checks the real Claude answer for the Ask tab. They call the Claude Code
//! program signed in on this Mac, use a little of the plan's allowance, and so
//! run only with QUIETDB_TEST_CLAUDE=1 (QUIETDB_CLAUDE_BIN picks the program).
//!
//! The schema is the sample `shop` database of `dev/seed/postgres.sql`.

use std::collections::HashMap;

use quietdb_core::ai::{self, PromptInput};
use quietdb_core::driver::CancelFlag;
use quietdb_core::model::{CatalogColumn, CatalogEntry, TableKind};

/// Tells the model where partner accounts live, so a question about them has a database to point at.
const EVAL_NOTE: &str = "Partner accounts live in the shop_db database, reached through the connection Shop prod.";

fn table(name: &str, cols: &[(&str, &str)]) -> CatalogEntry {
    CatalogEntry {
        schema: "shop".into(),
        table: name.into(),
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

fn shop() -> Vec<CatalogEntry> {
    vec![
        table(
            "customers",
            &[
                ("id", "bigint"),
                ("email", "character varying(200)"),
                ("full_name", "character varying(120)"),
                ("country", "character(2)"),
                ("is_vip", "boolean"),
                ("created_at", "timestamp with time zone"),
            ],
        ),
        table(
            "products",
            &[
                ("id", "bigint"),
                ("sku", "character varying(40)"),
                ("title", "character varying(200)"),
                ("price_cents", "bigint"),
            ],
        ),
        table(
            "orders",
            &[
                ("id", "bigint"),
                ("customer_id", "bigint"),
                ("status", "character varying(20)"),
                ("total_cents", "bigint"),
                ("placed_at", "timestamp with time zone"),
            ],
        ),
        table(
            "order_items",
            &[
                ("order_id", "bigint"),
                ("line_no", "bigint"),
                ("product_id", "bigint"),
                ("quantity", "bigint"),
            ],
        ),
    ]
}

fn shops_db() -> Vec<CatalogEntry> {
    let t = |name: &str, cols: &[(&str, &str)]| CatalogEntry {
        schema: "public".into(),
        ..table(name, cols)
    };
    vec![
        t(
            "shops",
            &[
                ("id", "bigint"),
                ("shop_url", "text"),
                ("name", "text"),
                ("platform", "text"),
                ("status", "text"),
                ("master_shop_id", "bigint"),
                ("created_at", "timestamp without time zone"),
                ("live_at", "timestamp without time zone"),
            ],
        ),
        t(
            "partner_accounts",
            &[
                ("partner_account_id", "character varying"),
                ("partner_account_name", "character varying"),
                ("is_active", "boolean"),
                ("account_owner", "character varying"),
                ("created_at", "timestamp without time zone"),
            ],
        ),
        t(
            "shops_partner_accounts",
            &[("shop_id", "bigint"), ("partner_account_id", "character varying")],
        ),
        t("shop_settings", &[("shop_url", "text"), ("config_type", "text")]),
    ]
}

async fn ask(question: &str) -> Option<ai::Answer> {
    ask_on(shop(), "app", question).await
}

async fn ask_on(catalog: Vec<CatalogEntry>, database: &str, question: &str) -> Option<ai::Answer> {
    ask_failed(catalog, database, question, None).await
}

async fn ask_failed(
    catalog: Vec<CatalogEntry>,
    database: &str,
    question: &str,
    failed_with: Option<&str>,
) -> Option<ai::Answer> {
    if std::env::var_os("QUIETDB_TEST_CLAUDE").is_none() {
        eprintln!("QUIETDB_TEST_CLAUDE not set; skipping real Claude checks");
        return None;
    }
    let bin = ai::find_claude().expect("claude program");
    let samples = HashMap::new();
    let connections = vec![
        "Local CockroachDB (shop): CockroachDB, database app".to_string(),
        "Shop prod: PostgreSQL, database shop_db".to_string(),
        "Shop audit prod: PostgreSQL, database shop_audit_db".to_string(),
    ];
    let prompt = ai::build_prompt(&PromptInput {
        engine: "CockroachDB",
        version: "CockroachDB CCL v26.4.1",
        database,
        catalog: &catalog,
        samples: &samples,
        note: EVAL_NOTE,
        connections: &connections,
        question,
        failed_with,
        current_query: None,
        current_aggregation: None,
    });
    let workdir = std::env::temp_dir().join("quietdb-ask-eval");
    let out = ai::run_claude(&bin, &workdir, &prompt, &CancelFlag::default())
        .await
        .expect("claude call");
    Some(ai::parse_answer(&out).expect("parseable answer"))
}

/// A question about partner accounts on the shop database is declined, not
/// answered with orders.
#[tokio::test]
async fn partner_question_on_the_shop_database_is_declined_not_answered_with_orders() {
    let Some(a) = ask("how many partner accounts with more then  10 shops we have?").await else {
        return;
    };
    assert!(!a.answerable, "answered with: {} / {}", a.query, a.aggregation);
    let missing = a.missing.to_lowercase();
    assert!(
        missing.contains("account") || missing.contains("partner"),
        "{}",
        a.missing
    );
    assert!(
        a.where_to_look.contains("shop_db") || a.where_to_look.contains("Shop prod"),
        "{}",
        a.where_to_look
    );
    assert!(a.query.is_empty() && a.aggregation.is_empty());
}

#[tokio::test]
async fn orders_question_on_the_shop_database_is_answered_about_orders() {
    let Some(a) = ask("how many orders are there per status?").await else {
        return;
    };
    assert!(a.answerable, "declined: {}", a.missing);
    for sql in [&a.query, &a.aggregation] {
        assert!(sql.to_lowercase().contains("shop.orders"), "{sql}");
    }
    assert!(a.aggregation.to_lowercase().contains("group by"));
}

/// The same question where the tables exist: both statements must be about
/// accounts and their shops, not about something else.
#[tokio::test]
async fn partner_question_where_the_tables_exist_is_answered_about_accounts() {
    let Some(a) = ask_on(
        shops_db(),
        "shop_db",
        "how many partner accounts with more then  10 shops we have?",
    )
    .await
    else {
        return;
    };
    assert!(a.answerable, "declined: {}", a.missing);
    for sql in [&a.query, &a.aggregation] {
        let sql = sql.to_lowercase();
        assert!(
            sql.contains("partner_accounts") || sql.contains("shops_partner_accounts"),
            "{sql}"
        );
        assert!(sql.contains("shop"), "{sql}");
    }
    assert!(
        a.aggregation.to_lowercase().contains("having") || a.aggregation.to_lowercase().contains("> 10"),
        "{}",
        a.aggregation
    );
}

/// When the Ask box holds a SQL query with a mistake, suggest the fix.
#[tokio::test]
async fn a_query_with_a_misspelled_table_gets_a_corrected_query() {
    let Some(a) = ask_failed(
        shop(),
        "app",
        "SELECT status, count(*) FROM shop.ordres GROUP BY status",
        Some("relation \"shop.ordres\" does not exist"),
    )
    .await
    else {
        return;
    };
    assert_eq!(a.kind, ai::AnswerKind::Fix, "{a:?}");
    let q = a.query.to_lowercase();
    assert!(q.contains("shop.orders") && q.contains("group by"), "{}", a.query);
    assert!(a.aggregation.is_empty());
}

/// Plain words that start with a SQL word are still a question.
#[tokio::test]
async fn words_that_start_with_a_sql_word_are_answered_as_a_question() {
    let Some(a) = ask_failed(
        shop(),
        "app",
        "show me how many orders there are per status",
        Some("syntax error at or near \"me\""),
    )
    .await
    else {
        return;
    };
    assert_eq!(a.kind, ai::AnswerKind::Question, "{a:?}");
    assert!(a.query.to_lowercase().contains("orders"), "{}", a.query);
}
