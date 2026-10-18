//! 9.2.0 — `pg_db_role_setting.setconfig` lists a role's defaults in the
//! order they were set, as PostgreSQL 18.6 does: one set again keeps its
//! place, a new one (or one reset and set again) goes last, and each name
//! is spelt as PostgreSQL spells it (`DateStyle`). SPG listed them sorted
//! by lowercased name.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(|v| match v {
                        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        other => spg_engine::eval::value_to_text(other),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => format!("ERROR: {err}"),
    }
}

#[test]
fn role_defaults_keep_the_order_they_were_set_in() {
    let mut e = Engine::new();
    // the cases were measured in PostgreSQL's database `postgres`
    let db = run(&mut e, "SELECT current_database()");
    for (sql, want) in CASES {
        let sql = &sql.replace("IN DATABASE postgres", &format!("IN DATABASE {db}"));
        let got = run(&mut e, sql);
        if want.chars().all(|c| c.is_ascii_uppercase() || c == ' ') {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
}

const CASES: &[(&str, &str)] = &[
    ("CREATE ROLE bob", "CREATE ROLE"),
    ("ALTER ROLE bob SET work_mem = '9MB'", "ALTER ROLE"),
    ("ALTER ROLE bob SET log_statement = 'all'", "ALTER ROLE"),
    (
        "SELECT setconfig FROM pg_db_role_setting WHERE setrole = 'bob'::regrole",
        "{work_mem=9MB,log_statement=all}",
    ),
    ("ALTER ROLE bob SET work_mem = '10MB'", "ALTER ROLE"),
    (
        "SELECT setconfig FROM pg_db_role_setting WHERE setrole = 'bob'::regrole",
        "{work_mem=10MB,log_statement=all}",
    ),
    ("ALTER ROLE bob RESET work_mem", "ALTER ROLE"),
    (
        "SELECT setconfig FROM pg_db_role_setting WHERE setrole = 'bob'::regrole",
        "{log_statement=all}",
    ),
    ("ALTER ROLE bob SET work_mem = '11MB'", "ALTER ROLE"),
    (
        "SELECT setconfig FROM pg_db_role_setting WHERE setrole = 'bob'::regrole",
        "{log_statement=all,work_mem=11MB}",
    ),
    (
        "ALTER ROLE bob IN DATABASE postgres SET work_mem = '1MB'",
        "ALTER ROLE",
    ),
    (
        "ALTER ROLE bob IN DATABASE postgres SET datestyle = 'ISO, YMD'",
        "ALTER ROLE",
    ),
    (
        "SELECT setdatabase <> 0, setconfig FROM pg_db_role_setting WHERE setrole = 'bob'::regrole ORDER BY 1",
        "f|{log_statement=all,work_mem=11MB}\nt|{work_mem=1MB,\"DateStyle=ISO, YMD\"}",
    ),
    ("ALTER ROLE bob RESET ALL", "ALTER ROLE"),
    (
        "SELECT setdatabase <> 0, setconfig FROM pg_db_role_setting WHERE setrole = 'bob'::regrole ORDER BY 1",
        "t|{work_mem=1MB,\"DateStyle=ISO, YMD\"}",
    ),
];
