//! 9.2.0 — PostgreSQL 18.6's system views as its catalogs describe them:
//! each has its `_RETURN` rule in `pg_rewrite` with PostgreSQL's oid and
//! the rule's dependencies in `pg_depend`, `pg_views` lists it with its
//! query, `pg_get_viewdef` and `pg_get_ruledef` print that query plain and
//! pretty, and `pg_class` gives it `relhasrules`, no access method and no
//! file, its columns never `attnotnull`. None of this was there: `pg_views`
//! listed no system view and `pg_get_viewdef('pg_roles')` was empty. The
//! answers are PostgreSQL's (the views' owner left out: it is the bootstrap
//! superuser, whose name differs).

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer: its rows, columns joined by `|`
/// and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
SELECT count(*), count(*) FILTER (WHERE rulename = '_RETURN'), md5(string_agg(row(oid, rulename, ev_class, ev_type, ev_enabled, is_instead)::text, ',' ORDER BY oid)) FROM pg_rewrite	147|145|aeb27c7e16b6db4d3600c0b35c5c7b29
SELECT count(*), md5(string_agg(row(schemaname, viewname, definition)::text, ',' ORDER BY schemaname, viewname)) FROM pg_views	145|02d45668cd48eeccbb3fb3b64b66b022
SELECT count(*), md5(string_agg(row(objid, refclassid, refobjid, refobjsubid, deptype)::text, ',' ORDER BY objid, refclassid, refobjid, refobjsubid, deptype)) FROM pg_depend WHERE classid = 'pg_rewrite'::regclass	569|48e781d2b093aa1d10c3b5a6134814ec
SELECT count(*), md5(string_agg(row(relname, relam, relfilenode, relhasrules, relreplident)::text, ',' ORDER BY oid)) FROM pg_class WHERE relnamespace::regnamespace::text IN ('pg_catalog', 'information_schema') AND relkind IN ('r', 'v')	213|715f04c1e7a990fb0f4b741e6da6b654
SELECT count(*) FILTER (WHERE a.attnotnull), count(*) FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid WHERE c.relnamespace::regnamespace::text IN ('pg_catalog', 'information_schema') AND c.relkind = 'v' AND a.attnum > 0	0|1497
SELECT md5(string_agg(row(pg_get_viewdef(c.oid), pg_get_viewdef(c.oid, true), pg_get_ruledef(r.oid), pg_get_ruledef(r.oid, true))::text, ',' ORDER BY c.oid)) FROM pg_class c JOIN pg_rewrite r ON r.ev_class = c.oid AND r.rulename = '_RETURN' WHERE c.relnamespace::regnamespace::text IN ('pg_catalog', 'information_schema') AND c.relkind = 'v'	04d99edc3fbe1b98db2b284251a87a73
SELECT md5(pg_get_viewdef('information_schema.tables')), md5(pg_get_viewdef('pg_roles', true)), md5(pg_get_viewdef('pg_catalog.pg_stats'))	844c95f09db89603b78a5cfdc895d49f|11630580fc2bcf17920f333b1ee60ac7|d56956fb5644d050bab87862b395d4ec
SELECT pg_get_ruledef(oid, true) FROM pg_rewrite WHERE ev_class = 'pg_stat_bgwriter'::regclass	CREATE RULE "_RETURN" AS\n    ON SELECT TO pg_stat_bgwriter DO INSTEAD  SELECT pg_stat_get_bgwriter_buf_written_clean() AS buffers_clean,\n    pg_stat_get_bgwriter_maxwritten_clean() AS maxwritten_clean,\n    pg_stat_get_buf_alloc() AS buffers_alloc,\n    pg_stat_get_bgwriter_stat_reset_time() AS stats_reset;
SELECT relhasrules, relam, relfilenode FROM pg_class WHERE oid = 'information_schema.views'::regclass	t|0|0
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
fn the_system_views_have_their_rules_and_queries() {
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
