//! 9.2.0 — what a statement says when a name it acts on is not there, and
//! a trigger that lands on the table it names.
//!
//! Every expectation is PostgreSQL 18.6's answer to the same statement.
//! Before: a utility statement on a schema that does not exist blamed the
//! relation; messages carried the internal key (`s1` NUL `t`, which cut
//! the wire field short); `public.t` and `nextval('s1.s')` lost their
//! qualifier; `ALTER TABLE IF EXISTS` was a syntax error; composite
//! attributes, `COMMENT ON TYPE` and `GRANT … ON TYPE` accepted types
//! that do not exist; and `CREATE TRIGGER … ON s1.t` attached the trigger
//! to `public.t` (9.1.0 too).

use crate::common;
use crate::e2e_error_position_900::{field, open, query, refused, run};
use std::net::TcpStream;

fn server(tag: &str) -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-missing-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let s = open(addrs.pgwire.as_ref().unwrap());
    (common::ChildGuard(raw), s)
}

/// The NOTICEs a statement that succeeds raises.
fn notices(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
    msgs.iter()
        .filter(|m| m.ty == b'N')
        .filter_map(|m| field(&m.body, b'M'))
        .collect()
}

fn one(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let row = msgs.iter().find(|m| m.ty == b'D').expect("a row");
    let len = i32::from_be_bytes(row.body[2..6].try_into().unwrap());
    if len < 0 {
        return "NULL".into();
    }
    String::from_utf8_lossy(&row.body[6..6 + len as usize]).into_owned()
}

fn setup(s: &mut TcpStream) {
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TABLE s1.t (a int)",
        "CREATE TABLE t0 (a int)",
        "CREATE TYPE mood AS ENUM ('a')",
    ] {
        run(s, sql);
    }
}

#[test]
fn a_missing_name_is_reported_the_way_postgresql_reports_it() {
    let (_child, mut s) = server("err");
    setup(&mut s);
    let schema = r#"schema "nosch" does not exist"#;
    for (sql, code, msg) in [
        ("ALTER TABLE nosch.t ADD COLUMN z int", "3F000", schema),
        ("DROP TABLE nosch.t", "3F000", schema),
        ("TRUNCATE nosch.t", "3F000", schema),
        ("CREATE INDEX ON nosch.t (a)", "3F000", schema),
        ("COMMENT ON TABLE nosch.t IS 'x'", "3F000", schema),
        ("DROP TRIGGER tr ON nosch.t", "3F000", schema),
        ("ALTER VIEW nosch.v RENAME TO w", "3F000", schema),
        (
            "DROP TABLE s1.nosuch",
            "42P01",
            r#"table "nosuch" does not exist"#,
        ),
        ("DROP VIEW s1.nov", "42P01", r#"view "nov" does not exist"#),
        (
            "DROP INDEX s1.noi",
            "42704",
            r#"index "noi" does not exist"#,
        ),
        (
            "TRUNCATE s1.nosuch",
            "42P01",
            r#"relation "s1.nosuch" does not exist"#,
        ),
        (
            "REFRESH MATERIALIZED VIEW s1.nov",
            "42P01",
            r#"relation "s1.nov" does not exist"#,
        ),
        (
            "TRUNCATE public.nosuch",
            "42P01",
            r#"relation "public.nosuch" does not exist"#,
        ),
        (
            "SELECT 'public.nosuch'::regclass",
            "42P01",
            r#"relation "public.nosuch" does not exist"#,
        ),
        (
            "SELECT nextval('s1.nos')",
            "42P01",
            r#"relation "s1.nos" does not exist"#,
        ),
        (
            "DROP TRIGGER tr ON s1.nosuch",
            "42P01",
            r#"relation "s1.nosuch" does not exist"#,
        ),
        (
            "DROP RULE r ON t0",
            "42704",
            r#"rule "r" for relation "t0" does not exist"#,
        ),
        (
            "DROP POLICY p ON t0",
            "42704",
            r#"policy "p" for table "t0" does not exist"#,
        ),
        (
            "DROP DOMAIN nodom",
            "42704",
            r#"type "nodom" does not exist"#,
        ),
        ("DROP DOMAIN mood", "42809", r#""mood" is not a domain"#),
        (
            "CREATE TYPE ct AS (a notype)",
            "42704",
            r#"type "notype" does not exist"#,
        ),
        (
            "COMMENT ON TYPE notype IS 'x'",
            "42704",
            r#"type "notype" does not exist"#,
        ),
        (
            "GRANT USAGE ON TYPE notype TO PUBLIC",
            "42704",
            r#"type "notype" does not exist"#,
        ),
        (
            "DROP FUNCTION f(notype)",
            "42704",
            r#"type "notype" does not exist"#,
        ),
    ] {
        let (got_code, got, _) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), got.as_str()), (code, msg), "{sql}");
    }
}

#[test]
fn if_exists_skips_with_postgresqls_words() {
    let (_child, mut s) = server("skip");
    setup(&mut s);
    for (sql, expected) in [
        (
            "DROP TABLE IF EXISTS nosch.t, nosuch",
            vec![
                r#"schema "nosch" does not exist, skipping"#,
                r#"table "nosuch" does not exist, skipping"#,
            ],
        ),
        (
            "ALTER TABLE IF EXISTS nosch.t ADD COLUMN z int",
            vec![r#"relation "t" does not exist, skipping"#],
        ),
        (
            "ALTER TABLE IF EXISTS ONLY nosuch ADD COLUMN z int",
            vec![r#"relation "nosuch" does not exist, skipping"#],
        ),
        (
            "ALTER SEQUENCE IF EXISTS nosch.s RESTART",
            vec![r#"relation "s" does not exist, skipping"#],
        ),
        (
            "DROP RULE IF EXISTS r ON s1.t",
            vec![r#"rule "r" for relation "s1.t" does not exist, skipping"#],
        ),
        (
            "DROP POLICY IF EXISTS p ON nosch.t",
            vec![r#"schema "nosch" does not exist, skipping"#],
        ),
        (
            "DROP DOMAIN IF EXISTS nodom",
            vec![r#"type "nodom" does not exist, skipping"#],
        ),
    ] {
        assert_eq!(notices(&mut s, sql), expected, "{sql}");
    }
    // and IF EXISTS does its work when the table is there
    notices(&mut s, "ALTER TABLE IF EXISTS s1.t ADD COLUMN b int");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 's1.t'::regclass AND attnum > 0"
        ),
        "a,b"
    );
}

/// Named only in `s1`: a lookup that dropped the schema would find
/// nothing, where `mood` would find public's.
#[test]
fn types_in_a_schema_are_found() {
    let (_child, mut s) = server("types");
    setup(&mut s);
    for sql in [
        "CREATE TYPE s1.feel AS ENUM ('x')",
        "CREATE DOMAIN s1.d AS int",
        "CREATE TYPE s1.ct AS (m s1.feel, d s1.d, n mood)",
        "COMMENT ON TYPE s1.feel IS 'c'",
        "COMMENT ON TYPE int4 IS 'c'",
        "COMMENT ON DOMAIN s1.d IS 'c'",
        "GRANT USAGE ON TYPE s1.feel, int4 TO PUBLIC",
        "GRANT USAGE ON DOMAIN s1.d TO PUBLIC",
        "DROP TYPE s1.ct",
        "DROP TYPE s1.d",
    ] {
        run(&mut s, sql);
    }
}

#[test]
fn a_trigger_lands_on_the_table_it_names() {
    let (_child, mut s) = server("trg");
    setup(&mut s);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE TABLE log (msg text)",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO log VALUES (TG_TABLE_SCHEMA || '.' || TG_TABLE_NAME); RETURN NEW; END $$",
        "CREATE TRIGGER tr BEFORE INSERT ON s1.t FOR EACH ROW EXECUTE FUNCTION f()",
        "INSERT INTO s1.t VALUES (1)",
        "INSERT INTO t VALUES (1)",
    ] {
        run(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT string_agg(msg, ',') FROM log"), "s1.t");
    assert_eq!(
        one(
            &mut s,
            "SELECT tgrelid::regclass::text FROM pg_trigger WHERE tgname = 'tr'"
        ),
        "s1.t"
    );
    // the same name on public's table is not it
    let (code, _, _) = refused(&mut s, "DROP TRIGGER tr ON t");
    assert_eq!(code, "42704");
    run(&mut s, "DROP TRIGGER tr ON s1.t");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_trigger WHERE tgname = 'tr'"
        ),
        "0"
    );
}
