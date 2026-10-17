//! 9.2.0 — the built-in table functions that read metadata, as PostgreSQL
//! 18.6 answers them: `pg_get_keywords()` and its relatives answered one
//! NULL, `pg_get_sequence_data` took only an oid, and `aclexplode` read an
//! `aclitem[]` literal as nothing.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("no rows for {sql}");
    };
    let cell = |v: &spg_storage::Value| match v {
        v if v.is_null() => String::new(),
        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        v => spg_engine::eval::value_to_text(v),
    };
    let row = |r: &spg_storage::Row| r.values.iter().map(cell).collect::<Vec<_>>().join("|");
    rows.iter().map(row).collect()
}

fn check(e: &mut Engine, cases: &[(&str, &[&str])]) {
    for (sql, want) in cases {
        assert_eq!(rows(e, sql), *want, "{sql}");
    }
}

#[test]
fn the_metadata_readers_answer_their_rows() {
    let mut e = Engine::new();
    check(
        &mut e,
        &[
            ("SELECT count(*) FROM pg_get_keywords()", &["494"]),
            (
                "SELECT count(*) FROM pg_get_keywords() WHERE barelabel",
                &["455"],
            ),
            (
                "SELECT word, catcode, catdesc FROM pg_get_keywords() \
                 WHERE word IN ('select', 'abort', 'between') ORDER BY 1",
                &[
                    "abort|U|unreserved",
                    "between|C|unreserved (cannot be function or type name)",
                    "select|R|reserved",
                ],
            ),
            (
                "SELECT pg_get_keywords() LIMIT 1",
                &["(abort,U,t,unreserved,\"can be bare label\")"],
            ),
            (
                "SELECT count(*) FROM (SELECT pg_get_keywords()) s",
                &["494"],
            ),
            ("SELECT count(*) FROM pg_ls_logicalmapdir()", &["0"]),
            ("SELECT count(*) FROM pg_ls_logicalsnapdir()", &["0"]),
            (
                "SELECT (SELECT count(*) FROM pg_show_all_settings()) = (SELECT count(*) FROM pg_settings)",
                &["t"],
            ),
            (
                "SELECT name, utc_offset FROM pg_timezone_names() WHERE name = 'Asia/Tokyo'",
                &["Asia/Tokyo|09:00:00"],
            ),
            (
                "SELECT * FROM pg_options_to_table('{a=1,b}')",
                &["a|1", "b|"],
            ),
            ("SELECT pg_options_to_table('{a=1}')", &["(a,1)"]),
        ],
    );
    for (sql, want) in [
        (
            "SELECT pg_options_to_table('{}'::text)",
            "function pg_options_to_table(text) does not exist",
        ),
        (
            "SELECT pg_timezone_abbrevs()",
            "function pg_timezone_abbrevs() does not exist",
        ),
        (
            "SELECT pg_mcv_list_items('x'::bytea)",
            "function pg_mcv_list_items(bytea) does not exist",
        ),
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
}

#[test]
fn aclexplode_and_pg_get_sequence_data_take_what_pg_takes() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SEQUENCE sq",
        "CREATE TABLE tt (id int)",
        "SELECT nextval('sq')",
    ] {
        e.execute(sql).unwrap();
    }
    check(
        &mut e,
        &[
            (
                "SELECT * FROM aclexplode('{postgres=r/postgres}'::aclitem[])",
                &["10|10|SELECT|f"],
            ),
            (
                "SELECT privilege_type, is_grantable FROM \
                 aclexplode('{postgres=arw*/postgres,=r/postgres}'::aclitem[]) ORDER BY 1",
                &["INSERT|f", "SELECT|f", "SELECT|f", "UPDATE|t"],
            ),
            ("SELECT * FROM pg_get_sequence_data('sq')", &["1|t"]),
            (
                "SELECT * FROM pg_get_sequence_data('sq'::regclass)",
                &["1|t"],
            ),
            ("SELECT (pg_get_sequence_data('sq')).last_value", &["1"]),
            ("SELECT pg_get_sequence_data('sq')", &["(1,t)"]),
            // one row always, of NULLs where the relation is no sequence
            ("SELECT * FROM pg_get_sequence_data(0)", &["|"]),
            ("SELECT * FROM pg_get_sequence_data('tt')", &["|"]),
        ],
    );
    let err = e
        .execute("SELECT * FROM pg_get_sequence_data('nosuch')")
        .unwrap_err()
        .to_string();
    assert!(err.contains(r#"relation "nosuch" does not exist"#), "{err}");
}
