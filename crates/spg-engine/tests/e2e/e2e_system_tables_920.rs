//! 9.2.0 — PostgreSQL 18.6's system tables in `pg_tables` and `pg_class`:
//! `pg_tables` lists pg_catalog's 64 and information_schema's 4, a catalog
//! with indexes and the eleven shared ones in `pg_global`; `pg_class` gives
//! the shared catalogs `relisshared` and that tablespace, every catalog
//! `relhasindex`, and `pg_stats` with the two views beside it
//! `security_barrier`. `pg_tables` listed no system table. The answers are
//! PostgreSQL's (the owner left out: it is the bootstrap superuser, whose
//! name differs).

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer: its rows, columns joined by `|`
/// and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
SELECT schemaname, count(*), count(*) FILTER (WHERE hasindexes), count(tablespace) FROM pg_tables WHERE schemaname IN ('pg_catalog', 'information_schema') GROUP BY 1 ORDER BY 1	information_schema|4|0|0\npg_catalog|64|64|11
SELECT md5(string_agg(row(schemaname, tablename, tablespace, hasindexes, hasrules, hastriggers, rowsecurity)::text, ',' ORDER BY schemaname, tablename)) FROM pg_tables WHERE schemaname IN ('pg_catalog', 'information_schema')	edb05fad30f7e3096b1668837e250531
SELECT md5(string_agg(row(relname, reltablespace, relisshared, relhasindex, reloptions)::text, ',' ORDER BY oid)) FROM pg_class WHERE relnamespace::regnamespace::text IN ('pg_catalog', 'information_schema') AND relkind IN ('r', 'v')	46c3007b94eb6561816975a9b3584344
SELECT string_agg(relname, ' ' ORDER BY relname) FROM pg_class WHERE relisshared AND relkind = 'r'	pg_auth_members pg_authid pg_database pg_db_role_setting pg_parameter_acl pg_replication_origin pg_shdepend pg_shdescription pg_shseclabel pg_subscription pg_tablespace
SELECT tablename, tablespace, hasindexes FROM pg_tables WHERE tablename IN ('pg_database', 'pg_class', 'sql_parts') ORDER BY 1	pg_class||t\npg_database|pg_global|t\nsql_parts||f
SELECT relname, reloptions FROM pg_class WHERE reloptions IS NOT NULL AND relnamespace = 11 ORDER BY 1	pg_stats|{security_barrier=true}\npg_stats_ext|{security_barrier=true}\npg_stats_ext_exprs|{security_barrier=true}
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        // a value of several lines, as rows are
                        v => spg_engine::eval::value_to_text(v).replace('\n', "\\n"),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let primary = spg_engine::sqlstate::without_table_suffix(&code, primary);
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn the_system_tables_are_listed_as_postgresql_lists_them() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
