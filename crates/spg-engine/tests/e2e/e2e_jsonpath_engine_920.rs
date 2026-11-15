//! The jsonpath engine against PostgreSQL 18.6: canonical `::jsonpath`
//! text, lax and strict evaluation, error SQLSTATEs and wording, the
//! silent flag, `vars`, exact numerics, datetime methods and the `_tz`
//! rules, `.keyvalue()` ids, the `@?` / `@@` operators and JSON_TABLE.
//!
//! The cases live in `jsonpath_920/*.txt`. Each is a statement, then one
//! `= ` line per line of psql's unaligned output from a live PostgreSQL
//! 18.6 server (session TimeZone UTC): columns joined by `|`, NULL as an
//! empty string, an error as `ERROR:  <SQLSTATE>: <message>` plus its
//! DETAIL / HINT lines.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "t" } else { "f" }.to_string(),
        v => spg_engine::eval::value_to_text(v),
    }
}

fn psql(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(cell).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(other) => format!("{other:?}"),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, hint) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let mut s = format!("ERROR:  {code}: {primary}");
            if let Some(d) = detail {
                s.push_str(&format!("\nDETAIL:  {d}"));
            }
            if let Some(h) = hint {
                s.push_str(&format!("\nHINT:  {h}"));
            }
            s
        }
    }
}

/// run every case and report all that differ from PG; a `set ...; select`
/// case runs the setting first, in a fresh engine
fn check(cases: &str) {
    let (mut bad, mut n) = (Vec::new(), 0);
    let mut e = Engine::new();
    for case in cases.split("\n\n").filter(|c| !c.trim().is_empty()) {
        let mut lines = case.trim_matches('\n').lines();
        let mut sql = lines.next().expect("statement line");
        let want: Vec<&str> = lines.map(|l| l.strip_prefix("= ").unwrap_or("")).collect();
        let mut fresh = None;
        if let Some((set, rest)) = sql.split_once("; ")
            && set.starts_with("set ")
        {
            let mut f = Engine::new();
            f.execute(set).unwrap();
            fresh = Some(f);
            sql = rest;
        }
        let got = psql(fresh.as_mut().unwrap_or(&mut e), sql);
        n += 1;
        if got != want.join("\n") {
            bad.push(format!("{sql}\n  want: {}\n  got:  {got}", want.join("\n")));
        }
    }
    assert!(n > 0, "no cases parsed");
    assert!(
        bad.is_empty(),
        "{} of {n} differ from PG:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn canonical_text_and_syntax_errors_match_pg() {
    check(include_str!("jsonpath_920/canonical.txt"));
}

#[test]
fn query_results_match_pg() {
    check(include_str!("jsonpath_920/queries.txt"));
}

#[test]
fn more_query_results_match_pg() {
    check(include_str!("jsonpath_920/queries_more.txt"));
}

#[test]
fn errors_numbers_regexes_and_tables_match_pg() {
    check(include_str!("jsonpath_920/semantics.txt"));
}

#[test]
fn datetime_methods_and_tz_rules_match_pg() {
    check(include_str!("jsonpath_920/datetime.txt"));
}

#[test]
fn an_untyped_operand_beside_jsonb_is_read_as_jsonpath() {
    // PG reads the string as jsonpath before any row is scanned
    let mut e = Engine::new();
    e.execute("create table jt (j jsonb)").unwrap();
    for (sql, want) in [
        (
            "select * from jt where j @? '$ ='",
            "syntax error at or near \"=\" of jsonpath input",
        ),
        (
            "select * from jt where j @@ '$.a +'",
            "syntax error at end of jsonpath input",
        ),
    ] {
        let err = e.execute(sql).expect_err(sql);
        let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!((&*code, msg.as_str()), ("42601", want), "{sql}");
    }
}

#[test]
fn a_time_precision_above_six_warns_like_pg() {
    let mut e = Engine::new();
    for (path, doc, ty) in [
        ("$.time(7)", "12:34:56.789", "TIME(7)"),
        ("$.time_tz(8)", "12:34:56.789+01", "TIME(8) WITH TIME ZONE"),
        ("$.timestamp(9)", "2020-01-01 12:34:56.789", "TIMESTAMP(9)"),
        (
            "$.timestamp_tz(7)",
            "2020-01-01 12:34:56.789+01",
            "TIMESTAMP(7) WITH TIME ZONE",
        ),
    ] {
        let _ = e.take_notices();
        let sql = format!("select jsonb_path_query_first('\"{doc}\"', '{path}')");
        e.execute(&sql).unwrap();
        let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
        assert_eq!(
            notices,
            [format!("{ty} precision reduced to maximum allowed, 6")]
        );
    }
}
