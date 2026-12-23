//! 9.2.0 — a built-in called with argument types none of its forms takes
//! is refused before any row is read: over an empty table `abs(text)`,
//! `upper(timestamptz)`, `date_trunc(text, text)` and `length(integer)`
//! answered nothing where PostgreSQL 18.6 raises 42883, and only a row
//! made SPG refuse them. A user function of that name is called instead.
//! Expected values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_builtin_call_no_form_takes_is_refused_over_no_rows() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE fe (t text, z timestamptz, i int)")
        .unwrap();
    for (sql, want) in [
        ("SELECT abs(t) FROM fe", "function abs(text) does not exist"),
        (
            "SELECT upper(z) FROM fe",
            "function upper(timestamp with time zone) does not exist",
        ),
        (
            "SELECT date_trunc(t, t) FROM fe",
            "function date_trunc(text, text) does not exist",
        ),
        (
            "SELECT length(i) FROM fe",
            "function length(integer) does not exist",
        ),
        (
            "SELECT t FROM fe WHERE abs(t) > 0",
            "function abs(text) does not exist",
        ),
        (
            "SELECT sum(abs(t)) FROM fe",
            "function abs(text) does not exist",
        ),
    ] {
        let err = db.query(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
    // forms that exist, and an untyped literal, answer as before
    let rows = db
        .query("SELECT abs('5'), upper('x'), length(t), date_trunc('day', z) FROM fe")
        .unwrap();
    assert_eq!(rows.len(), 0);
    db.execute("CREATE FUNCTION abs(x text) RETURNS int LANGUAGE sql AS 'select 1'")
        .unwrap();
    db.execute("INSERT INTO fe (t) VALUES ('a')").unwrap();
    assert_eq!(
        db.query("SELECT abs(t) FROM fe").unwrap()[0][0],
        Value::Int(1)
    );
}

/// `x AT TIME ZONE z` is `pg_catalog.timezone(z, x)`, refused for a text,
/// varchar or integer `x` and an integer zone, rows or none; a date reads
/// as timestamptz. Expected values are PostgreSQL 18.6's.
#[test]
fn at_time_zone_refuses_a_value_no_form_takes() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE az (t text, i int, d date, z timestamptz, v varchar)")
        .unwrap();
    for (sql, want) in [
        ("SELECT t AT TIME ZONE 'JST' FROM az", "(unknown, text)"),
        ("SELECT i AT TIME ZONE 'JST' FROM az", "(unknown, integer)"),
        (
            "SELECT v AT TIME ZONE 'JST' FROM az",
            "(unknown, character varying)",
        ),
        (
            "SELECT z AT TIME ZONE i FROM az",
            "(integer, timestamp with time zone)",
        ),
    ] {
        let err = db.query(sql).unwrap_err().to_string();
        let want = format!("function pg_catalog.timezone{want} does not exist");
        assert!(err.contains(&want), "{sql}: {err}");
    }
    db.execute("INSERT INTO az VALUES ('x', 1, '2020-01-01', '2020-01-01 00:00+00', 'y')")
        .unwrap();
    let err = db
        .query("SELECT t AT TIME ZONE 'JST' FROM az")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("function pg_catalog.timezone(unknown, text) does not exist"),
        "{err}"
    );
    let ok = db
        .query("SELECT (d AT TIME ZONE 'JST')::text FROM az")
        .unwrap();
    assert_eq!(ok[0][0], Value::text("2020-01-01 09:00:00"));
}

const HINT: &str = "HINT:  No function matches the given name and argument types. You might need \
                    to add explicit type casts.";

/// Each `sql` refused with `want` over an empty `ej` and over one row, and
/// `ej` left as it was.
fn refused_with_and_without_a_row(cases: &[(&str, &str)]) {
    for row in [false, true] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE TABLE ej (x text, n int)").unwrap();
        if row {
            db.execute("INSERT INTO ej VALUES ('Abc', 2)").unwrap();
        }
        for (sql, call) in cases {
            let err = db.execute(sql).unwrap_err().to_string();
            let want = format!("function {call} does not exist\n{HINT}");
            assert!(err.contains(&want), "row {row}: {sql}: {err}");
        }
        let left = db.query("SELECT x, n FROM ej").unwrap();
        assert_eq!(left.len(), usize::from(row));
        if row {
            assert_eq!(left[0], [Value::text("Abc"), Value::Int(2)]);
        }
    }
}

/// The same for a call that reads no column, whose types alone decide it.
#[test]
fn a_call_over_constants_no_form_takes_is_refused() {
    refused_with_and_without_a_row(&[
        (
            "SELECT upper(now()) FROM ej",
            "upper(timestamp with time zone)",
        ),
        (
            "SELECT date_trunc('day'::text, 'x'::text) FROM ej",
            "date_trunc(text, text)",
        ),
        ("SELECT length(1) FROM ej", "length(integer)"),
        ("SELECT lower(true) FROM ej", "lower(boolean)"),
        ("PREPARE p1 AS SELECT abs('q'::text) FROM ej", "abs(text)"),
        ("SELECT 1 FROM ej WHERE abs('q'::text) > 0", "abs(text)"),
        ("SELECT substr(1, 2) FROM ej", "substr(integer, integer)"),
        (
            "SELECT substring(1, 2) FROM ej",
            "substring(integer, integer)",
        ),
        ("SELECT md5(5) FROM ej", "md5(integer)"),
        ("SELECT ABS('q'::text)", "abs(text)"),
        ("SELECT power(true, 2) FROM ej", "power(boolean, integer)"),
        (
            "SELECT date_trunc('day', 1) FROM ej",
            "date_trunc(unknown, integer)",
        ),
        ("SELECT upper(1::int8) FROM ej", "upper(bigint)"),
        (
            "SELECT mod(7.5::float8, 2::float8) FROM ej",
            "mod(double precision, double precision)",
        ),
        ("SELECT upper(1::int2) FROM ej", "upper(smallint)"),
        ("SELECT upper('1'::numeric(4, 1)) FROM ej", "upper(numeric)"),
        (
            "SELECT upper('12:00'::time(3)) FROM ej",
            "upper(time without time zone)",
        ),
        ("SELECT upper(current_date) FROM ej", "upper(date)"),
        ("SELECT upper(DATE '2020-01-01') FROM ej", "upper(date)"),
        ("SELECT upper(INTERVAL '1 day') FROM ej", "upper(interval)"),
        ("SELECT 1 FROM ej ORDER BY sqrt('4'::text)", "sqrt(text)"),
        (
            "SELECT n FROM ej GROUP BY n HAVING abs('q'::text) > 0",
            "abs(text)",
        ),
        // the first one written is named
        ("SELECT ceil('1'::text), floor(true) FROM ej", "ceil(text)"),
        ("SELECT abs(x), length(1) FROM ej", "abs(text)"),
        ("SELECT length(1), abs(x) FROM ej", "length(integer)"),
    ]);
}

#[test]
fn such_a_call_is_refused_in_writes_views_and_subqueries() {
    refused_with_and_without_a_row(&[
        ("INSERT INTO ej (x) VALUES (upper(1))", "upper(integer)"),
        (
            "INSERT INTO ej (x) SELECT upper(1) FROM ej",
            "upper(integer)",
        ),
        ("UPDATE ej SET x = upper(1)", "upper(integer)"),
        ("DELETE FROM ej WHERE lower(true) = 'x'", "lower(boolean)"),
        (
            "CREATE VIEW vv AS SELECT length(1) FROM ej",
            "length(integer)",
        ),
        (
            "CREATE MATERIALIZED VIEW mv AS SELECT length(1) FROM ej",
            "length(integer)",
        ),
        (
            "CREATE TABLE ct AS SELECT length(1) FROM ej",
            "length(integer)",
        ),
        ("SELECT (SELECT length(1)) FROM ej", "length(integer)"),
        (
            "SELECT 1 FROM ej WHERE EXISTS (SELECT upper(now()))",
            "upper(timestamp with time zone)",
        ),
        (
            "SELECT * FROM (SELECT upper(1) AS q FROM ej) s",
            "upper(integer)",
        ),
        (
            "WITH c AS (SELECT lower(true) FROM ej) SELECT * FROM c",
            "lower(boolean)",
        ),
    ]);
}

/// Forms PostgreSQL 18.6 takes, an untyped literal among them, and the ones
/// written in SQL's own syntax.
#[test]
fn a_call_over_constants_a_form_takes_is_kept() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE ej (x text)").unwrap();
    let cases = [
        ("upper('a')", "A"),
        ("length('abc')", "3"),
        ("abs(-1)", "1"),
        ("abs('1')", "1"),
        ("lower('A'::varchar)", "a"),
        ("upper('a'::char(3))", "A"),
        ("upper('a'::name)", "A"),
        ("substr('abc', 2)", "bc"),
        ("sqrt(4::int2)", "2"),
        ("date_trunc('day', DATE '2020-02-03')::date", "2020-02-03"),
        ("length(now()::text) > 0", "true"),
        ("coalesce(lower(null), 'none')", "none"),
        ("substring('abc' from 2)", "bc"),
        ("trim(' a ')", "a"),
        ("extract(year from DATE '2020-02-03')", "2020"),
        ("concat(1, true)", "1t"),
        ("greatest(1, 2)", "2"),
        ("pg_catalog.length('a')", "1"),
    ];
    for (call, _) in cases {
        let rows = db.query(&format!("SELECT {call} FROM ej")).unwrap();
        assert_eq!(rows.len(), 0, "{call}");
    }
    db.execute("INSERT INTO ej VALUES ('a')").unwrap();
    for (call, want) in cases {
        let rows = db
            .query(&format!("SELECT ({call})::text FROM ej"))
            .unwrap_or_else(|e| panic!("{call}: {e}"));
        assert_eq!(rows[0][0], Value::text(want), "{call}");
    }
}

#[test]
fn a_user_function_answers_instead_of_the_refusal() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE ej (x text)").unwrap();
    db.execute("INSERT INTO ej VALUES ('a')").unwrap();
    db.execute("CREATE FUNCTION length(v int) RETURNS int LANGUAGE sql AS 'SELECT 41 + v'")
        .unwrap();
    let rows = db.query("SELECT length(1) FROM ej").unwrap();
    assert_eq!(rows[0][0], Value::Int(42));
    db.execute("DROP FUNCTION length(int)").unwrap();
    let err = db.query("SELECT length(1) FROM ej").unwrap_err();
    let err = err.to_string();
    assert!(
        err.contains("function length(integer) does not exist"),
        "{err}"
    );
}

/// Every signature PostgreSQL 18.6 accepts among the names judged so, run
/// as a statement: none is refused, and one it refuses is, by name.
#[test]
fn no_judged_name_loses_a_form() {
    const SIGNATURES: &str =
        include_str!("../../../spg-engine/tests/fixtures/constant_call_signatures.tsv");
    let types = [
        ("16", "boolean"),
        ("17", "bytea"),
        ("20", "bigint"),
        ("21", "smallint"),
        ("23", "integer"),
        ("25", "text"),
        ("114", "json"),
        ("700", "real"),
        ("701", "double precision"),
        ("1042", "character"),
        ("1043", "character varying"),
        ("1082", "date"),
        ("1083", "time without time zone"),
        ("1114", "timestamp without time zone"),
        ("1184", "timestamp with time zone"),
        ("1186", "interval"),
        ("1266", "time with time zone"),
        ("1700", "numeric"),
        ("2950", "uuid"),
        ("3802", "jsonb"),
    ];
    let name_of =
        |oid: &str| (types.iter().find(|(o, _)| *o == oid)).map_or("unknown", |(_, name)| *name);
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE ej (x text)").unwrap();
    let (mut kept, mut refused, mut worded_otherwise) = (0, 0, Vec::new());
    for line in SIGNATURES.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let count: usize = f[1].parse().unwrap();
        let mut outcome = |signature: &[&str]| {
            let args: Vec<String> = (signature.iter())
                .map(|oid| match name_of(oid) {
                    "unknown" => "NULL".into(),
                    "character" => "NULL::bpchar".into(),
                    name => format!("NULL::{name}"),
                })
                .collect();
            let names: Vec<&str> = signature.iter().map(|oid| name_of(oid)).collect();
            // bare, it is `POSITION(a IN b)`
            let called = match f[0] {
                "position" => "\"position\"",
                name => name,
            };
            let ran = db.query(&format!("SELECT {called}({}) FROM ej", args.join(", ")));
            let want = format!("function {}({}) does not exist", f[0], names.join(", "));
            let err = ran.err().map(|e| e.to_string()).unwrap_or_default();
            (err.contains(&want), err)
        };
        let taken: Vec<&str> = f[3].split(';').filter(|s| !s.is_empty()).collect();
        for signature in &taken {
            let signature: Vec<&str> = signature.split(',').collect();
            let (gone, err) = outcome(&signature);
            assert!(!gone, "{}{signature:?}: {err}", f[0]);
            kept += 1;
        }
        let first = (types.iter())
            .map(|(oid, _)| vec![*oid; count])
            .find(|s| !taken.contains(&s.join(",").as_str()));
        let (gone, err) = outcome(&first.unwrap());
        assert!(!err.is_empty(), "{}/{count} answered", f[0]);
        if !gone {
            worded_otherwise.push(format!("{}/{count}", f[0]));
        }
        refused += 1;
    }
    assert_eq!((kept, refused), (3_280, 368));
    // refused as the calls they are rewritten to
    assert_eq!(worded_otherwise, ["age/1", "date_add/2", "date_subtract/2"]);
}
