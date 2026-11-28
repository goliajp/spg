//! 9.2.0 — a user aggregate named as a built-in one is called where
//! PostgreSQL 18.6 calls it: where its argument types match better than
//! the built-in's (`sum(text)`, which no built-in takes; `count(int)` over
//! `count("any")`), and not where pg_catalog, searched first, has the same
//! signature (`max(text)`), a window call too. SPG called the built-in
//! whatever the user had made, refused `INITCOND = ''`, and answered a
//! built-in `sum` or `avg` of a type it does not take with a message of
//! its own. (`avg(money)`, which PostgreSQL refuses, SPG answers on purpose.)

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer, as in the system index cases;
/// each group, opened by `/*g*/`, in an engine of its own, as PostgreSQL
/// ran each in its own rolled-back transaction.
const CASES: &str = r#"
/*g*/ CREATE AGGREGATE sum(text) (sfunc = textcat, stype = text, initcond = '')	
SELECT sum(x) FROM (VALUES ('a'), ('b')) v(x)	ab
/*g*/ CREATE AGGREGATE sum(text) (sfunc = textcat, stype = text, initcond = '')	
SELECT sum(n) FROM (VALUES (1), (2)) v(n)	3
/*g*/ CREATE AGGREGATE sum(text) (sfunc = textcat, stype = text, initcond = '')	
SELECT sum(x::text) FROM (VALUES (1), (2)) v(x)	12
/*g*/ CREATE AGGREGATE sum(text) (sfunc = textcat, stype = text, initcond = '')	
SELECT sum('q')	q
/*g*/ CREATE AGGREGATE max(text) (sfunc = textcat, stype = text)	
SELECT max(x) FROM (VALUES ('a'), ('b')) v(x)	b
/*g*/ CREATE FUNCTION mc(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2 * 10'	
CREATE AGGREGATE count(int) (sfunc = mc, stype = int, initcond = '0')	
SELECT count(n), count(*) FROM (VALUES (1), (2)) v(n)	30|2
/*g*/ CREATE AGGREGATE sum(text) (sfunc = textcat, stype = text, initcond = '')	
SELECT sum(x) OVER (ORDER BY x) FROM (VALUES ('a'), ('b')) v(x)	a\nab
/*g*/ CREATE AGGREGATE sum(text) (sfunc = textcat, stype = text, initcond = '')	
SELECT pg_catalog.sum(n), public.sum(x) FROM (VALUES (1, 'a'), (2, 'b')) v(n, x)	3|ab
/*g*/ CREATE SCHEMA zs9	
CREATE TABLE zt9 (x text)	
INSERT INTO zt9 VALUES ('a'), ('b')	
CREATE AGGREGATE zs9.sum(text) (sfunc = textcat, stype = text, initcond = '')	
SELECT sum(x) FROM zt9	ERROR: 42883: function sum(text) does not exist
/*g*/ CREATE SCHEMA zs10	
CREATE TABLE zt10 (x text)	
INSERT INTO zt10 VALUES ('a'), ('b')	
CREATE AGGREGATE zs10.sum(text) (sfunc = textcat, stype = text, initcond = '')	
SET search_path = zs10, public	
SELECT sum(x) FROM zt10	ab
/*g*/ CREATE TABLE zm11 (m money, s text, b bool)	
SELECT sum(s) FROM zm11	ERROR: 42883: function sum(text) does not exist
/*g*/ CREATE TABLE zm12 (m money, s text, b bool)	
SELECT sum('1'), 1	ERROR: 42725: function sum(unknown) is not unique
/*g*/ CREATE TABLE zm13 (m money, s text, b bool)	
SELECT avg(b) OVER () FROM zm13	ERROR: 42883: function avg(boolean) does not exist
/*g*/ SELECT sum(now())	ERROR: 42883: function sum(timestamp with time zone) does not exist
/*g*/ CREATE FUNCTION mc(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2 * 10'	
CREATE AGGREGATE count(int) (sfunc = mc, stype = int, initcond = '0')	
SELECT count(n) OVER (ORDER BY n) FROM (VALUES (1), (2)) v(n)	10\n30
"#;

#[test]
fn a_user_aggregate_named_as_a_built_in_is_called_where_postgresql_calls_it() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        // `/*g*/` opens a group
        if line.starts_with("/*g*/") {
            e = Engine::new();
        }
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // a Describe refuses it as the statement's execution does
    let mut e = Engine::new();
    e.execute("CREATE TABLE zd (s text)").unwrap();
    let stmt = spg_sql::parser::parse_statement("SELECT sum(s) FROM zd").unwrap();
    let err = e.describe_prepared_checked(&stmt).unwrap_err();
    assert!(
        format!("{err}").contains("function sum(text) does not exist"),
        "{err}"
    );
}
