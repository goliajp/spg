//! How a `COLLATE` name resolves on the PostgreSQL wire, against
//! PostgreSQL 18.6: the schema a refusal names, the case an unquoted name
//! is folded to, which locale spellings `pg_collation` has, every
//! statement position a name is resolved in at Parse, the type refused
//! before the name, PL/pgSQL declarations, and a collation a user made
//! under a name MySQL also has.

use crate::common;
use crate::e2e_error_position_900::{
    PgMessage, field, open, query, read_until_ready, run, send_msg,
};
use std::net::TcpStream;

fn parse_only(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    let mut body = vec![0];
    body.extend_from_slice(sql.as_bytes());
    body.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &body);
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

/// `[SQLSTATE, message, position]` of the ErrorResponse in `msgs`.
fn error_of(msgs: &[PgMessage], sql: &str) -> [String; 3] {
    let e = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: answered instead of refusing"));
    (*b"CMP").map(|c| field(&e.body, c).unwrap_or_default())
}

fn accepted(msgs: &[PgMessage], sql: &str) {
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
}

/// The first column of each DataRow, as text.
fn rows(msgs: &[PgMessage]) -> Vec<String> {
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|m| {
            let len = i32::from_be_bytes(m.body[2..6].try_into().unwrap());
            let len = usize::try_from(len).unwrap();
            String::from_utf8_lossy(&m.body[6..6 + len]).into_owned()
        })
        .collect()
}

fn missing(name: &str) -> String {
    format!("collation \"{name}\" for encoding \"UTF8\" does not exist")
}

fn server() -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-collnames-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE t(a text, n int)");
    run(&mut s, "INSERT INTO t VALUES ('b', 1), ('A', 2)");
    run(&mut s, "CREATE TABLE e(a text)");
    run(
        &mut s,
        "CREATE COLLATION mycoll (provider = icu, locale = 'und')",
    );
    (guard, s)
}

/// Each statement refused with `missing(name)` at `pos`, over a simple
/// Query and at Parse alike.
fn refuses_at_parse(s: &mut TcpStream, cases: &[(&str, &str, usize)]) {
    for &(sql, name, pos) in cases {
        let want = ["42704".to_string(), missing(name), pos.to_string()];
        assert_eq!(error_of(&query(s, sql), sql), want, "{sql} (simple)");
        assert_eq!(error_of(&parse_only(s, sql), sql), want, "{sql} (Parse)");
    }
}

fn answers(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        accepted(&query(s, sql), sql);
        accepted(&parse_only(s, sql), sql);
    }
}

/// PostgreSQL names the schema a qualified name was looked up in; SPG
/// dropped a written `pg_catalog.`, and so also found a collation of
/// `public` under it.
#[test]
fn a_pg_catalog_name_keeps_its_schema() {
    let (_guard, mut s) = server();
    refuses_at_parse(
        &mut s,
        &[
            ("SELECT 'x' COLLATE pg_catalog.nope", "pg_catalog.nope", 12),
            (
                "SELECT 'x' COLLATE pg_catalog.\"nope\"",
                "pg_catalog.nope",
                12,
            ),
            (
                "SELECT 'x' COLLATE pg_catalog.utf8mb4_bin",
                "pg_catalog.utf8mb4_bin",
                12,
            ),
            (
                "SELECT a FROM t WHERE a = 'x' COLLATE pg_catalog.nope",
                "pg_catalog.nope",
                31,
            ),
            (
                "SELECT a FROM t ORDER BY a COLLATE pg_catalog.nope",
                "pg_catalog.nope",
                28,
            ),
            (
                "SELECT 'x' COLLATE pg_catalog.mycoll",
                "pg_catalog.mycoll",
                12,
            ),
        ],
    );
    answers(
        &mut s,
        &[
            "SELECT 'x' COLLATE pg_catalog.\"C\"",
            "SELECT 'x' COLLATE pg_catalog.\"default\"",
            "SELECT 'x' COLLATE pg_catalog.default",
            "SELECT 'x' COLLATE public.mycoll",
            "SELECT a FROM t ORDER BY a COLLATE pg_catalog.\"C\"",
        ],
    );
    let sql = "SELECT a FROM t ORDER BY a COLLATE pg_catalog.\"C\"";
    assert_eq!(rows(&query(&mut s, sql)), ["A", "b"], "{sql}");
}

/// An unquoted name is folded to lower case, and `c` and `posix` name
/// nothing; `"C"` and `"POSIX"` do.
#[test]
fn an_unquoted_c_is_folded_and_names_nothing() {
    let (_guard, mut s) = server();
    refuses_at_parse(
        &mut s,
        &[
            ("SELECT 'x' COLLATE C", "c", 12),
            ("SELECT 'x' COLLATE c", "c", 12),
            ("SELECT 'x' COLLATE POSIX", "posix", 12),
            ("SELECT a FROM t ORDER BY a COLLATE C", "c", 28),
            ("SELECT a FROM t WHERE a COLLATE C < 'a'", "c", 25),
        ],
    );
    for (sql, name) in [
        ("CREATE TABLE c7(a text COLLATE C)", "c"),
        ("CREATE TABLE c8(a text COLLATE POSIX)", "posix"),
    ] {
        let want = ["42704".to_string(), missing(name), "24".to_string()];
        assert_eq!(error_of(&query(&mut s, sql), sql), want, "{sql}");
    }
    answers(
        &mut s,
        &[
            "SELECT 'x' COLLATE \"C\"",
            "SELECT 'x' COLLATE \"POSIX\"",
            "SELECT 'x' COLLATE UCS_BASIC",
            "SELECT 'x' COLLATE Unicode",
            "SELECT 'x' COLLATE MyColl",
            "SELECT a FROM t ORDER BY a COLLATE \"C\"",
        ],
    );
    run(&mut s, "CREATE TABLE ok1(a text COLLATE \"C\")");
    run(
        &mut s,
        "CREATE TABLE ok2(a text COLLATE pg_catalog.\"POSIX\")",
    );
}

/// A COLLATE in an expression names a row of `pg_collation`: the locale
/// spellings PostgreSQL 18.6's own catalogue lacks are refused, as there.
#[test]
fn an_expression_collation_is_one_pg_collation_lists() {
    let (_guard, mut s) = server();
    refuses_at_parse(
        &mut s,
        &[
            ("SELECT 'x' COLLATE \"de_DE.utf8\"", "de_DE.utf8", 12),
            ("SELECT 'x' COLLATE \"de_DE\"", "de_DE", 12),
            ("SELECT 'x' COLLATE \"en_US.UTF-8\"", "en_US.UTF-8", 12),
            ("SELECT 'x' COLLATE \"C.UTF-8\"", "C.UTF-8", 12),
            ("SELECT 'x' COLLATE \"ja_JP.utf8\"", "ja_JP.utf8", 12),
            (
                "SELECT a FROM t ORDER BY a COLLATE \"de_DE.utf8\"",
                "de_DE.utf8",
                28,
            ),
        ],
    );
    answers(
        &mut s,
        &[
            "SELECT 'x' COLLATE \"en_US.utf8\"",
            "SELECT 'x' COLLATE \"en_US\"",
            "SELECT 'x' COLLATE \"C.utf8\"",
            "SELECT 'x' COLLATE \"de-DE-x-icu\"",
            "SELECT 'x' COLLATE \"de-x-icu\"",
            "SELECT 'x' COLLATE \"und-x-icu\"",
        ],
    );
}

/// PostgreSQL resolves the names of MERGE, of LIMIT and OFFSET, and of a
/// CREATE TABLE AS or CREATE MATERIALIZED VIEW query at Parse; SPG ran
/// MERGE without looking, and the rest at Execute.
#[test]
fn every_position_is_resolved_at_parse() {
    let (_guard, mut s) = server();
    refuses_at_parse(
        &mut s,
        &[
            (
                "MERGE INTO t USING e ON t.a = e.a COLLATE nope WHEN MATCHED THEN DELETE",
                "nope",
                35,
            ),
            (
                "MERGE INTO t USING e ON t.a = e.a WHEN MATCHED THEN UPDATE SET a = e.a COLLATE nope",
                "nope",
                72,
            ),
            (
                "MERGE INTO t USING e ON t.a = e.a WHEN NOT MATCHED THEN INSERT (a) VALUES (e.a COLLATE nope)",
                "nope",
                80,
            ),
            (
                "MERGE INTO t USING (SELECT a COLLATE nope AS a FROM e) s ON t.a = s.a WHEN MATCHED THEN DELETE",
                "nope",
                30,
            ),
            (
                "MERGE INTO t USING e ON t.a = e.a WHEN MATCHED AND e.a COLLATE nope = 'x' THEN DELETE",
                "nope",
                56,
            ),
            ("SELECT a FROM t LIMIT length('x' COLLATE nope)", "nope", 34),
            (
                "SELECT a FROM t OFFSET length('x' COLLATE nope)",
                "nope",
                35,
            ),
            (
                "CREATE MATERIALIZED VIEW mv2 AS SELECT a COLLATE nope AS a FROM t",
                "nope",
                42,
            ),
            (
                "CREATE TABLE ctas AS SELECT a COLLATE nope AS a FROM t",
                "nope",
                31,
            ),
        ],
    );
    answers(
        &mut s,
        &["MERGE INTO t USING e ON t.a = e.a COLLATE \"C\" WHEN MATCHED THEN DELETE"],
    );
}

/// The operand's type is refused before the name is looked up, a MySQL
/// spelling included.
#[test]
fn a_collation_on_an_integer_is_a_type_error_first() {
    let (_guard, mut s) = server();
    for sql in [
        "SELECT n COLLATE utf8mb4_bin FROM t",
        "SELECT n COLLATE nocase FROM t",
        "SELECT 1 COLLATE utf8mb4_bin",
        "SELECT n COLLATE pg_catalog.nope FROM t",
    ] {
        let want = [
            "42804".to_string(),
            "collations are not supported by type integer".to_string(),
            "10".to_string(),
        ];
        assert_eq!(error_of(&query(&mut s, sql), sql), want, "{sql} (simple)");
        assert_eq!(
            error_of(&parse_only(&mut s, sql), sql),
            want,
            "{sql} (Parse)"
        );
    }
}

/// A PL/pgSQL variable's collation is resolved when the function is made
/// and before a DO block runs, MySQL's spellings refused as anywhere else.
#[test]
fn a_plpgsql_declaration_resolves_its_collation() {
    let (_guard, mut s) = server();
    for (sql, name) in [
        (
            "CREATE FUNCTION f1() RETURNS text LANGUAGE plpgsql AS $$ DECLARE x text COLLATE utf8mb4_bin; BEGIN RETURN 'a'; END $$",
            "utf8mb4_bin",
        ),
        (
            "CREATE FUNCTION f2() RETURNS text LANGUAGE plpgsql AS $$ DECLARE x text COLLATE nope; BEGIN RETURN 'a'; END $$",
            "nope",
        ),
        (
            "CREATE FUNCTION f4() RETURNS text LANGUAGE plpgsql AS $$ BEGIN DECLARE y text COLLATE nocase; BEGIN RETURN 'a'; END; END $$",
            "nocase",
        ),
        (
            "DO $$ DECLARE x text COLLATE utf8mb4_bin; BEGIN NULL; END $$",
            "utf8mb4_bin",
        ),
        (
            "DO $$ DECLARE x text COLLATE nocase := 'a'; BEGIN NULL; END $$",
            "nocase",
        ),
    ] {
        let [code, msg, _] = error_of(&query(&mut s, sql), sql);
        assert_eq!([code, msg], ["42704".to_string(), missing(name)], "{sql}");
    }
    run(
        &mut s,
        "CREATE FUNCTION f3() RETURNS text LANGUAGE plpgsql AS $$ DECLARE x text COLLATE \"C\"; y text COLLATE mycoll; BEGIN x := 'a'; RETURN x; END $$",
    );
    assert_eq!(rows(&query(&mut s, "SELECT f3()")), ["a"]);
    run(
        &mut s,
        "DO $$ DECLARE x text COLLATE mycoll := 'a'; BEGIN NULL; END $$",
    );
}

/// A collation a user made under a name MySQL also has is that user's
/// collation on the PostgreSQL wire, as PostgreSQL 18.6 finds it.
#[test]
fn a_user_collation_with_a_mysql_name_resolves() {
    let (_guard, mut s) = server();
    run(
        &mut s,
        "CREATE COLLATION utf8mb4_bin (provider = icu, locale = 'und')",
    );
    run(
        &mut s,
        "CREATE COLLATION nocase (provider = icu, locale = 'und')",
    );
    answers(
        &mut s,
        &[
            "SELECT 'x' COLLATE utf8mb4_bin",
            "SELECT 'x' COLLATE public.utf8mb4_bin",
            "SELECT 'x' COLLATE \"utf8mb4_bin\"",
            "SELECT a FROM t ORDER BY a COLLATE utf8mb4_bin",
            "MERGE INTO t USING e ON t.a = e.a COLLATE utf8mb4_bin WHEN MATCHED THEN DELETE",
        ],
    );
    // the user's deterministic root collation, not SPG's case-insensitive one
    assert_eq!(
        rows(&query(&mut s, "SELECT 'a' COLLATE nocase = 'A'")),
        ["f"]
    );
    assert_eq!(
        rows(&query(
            &mut s,
            "SELECT a FROM t ORDER BY a COLLATE utf8mb4_bin"
        )),
        ["A", "b"]
    );
    run(
        &mut s,
        "DO $$ DECLARE x text COLLATE utf8mb4_bin := 'a'; BEGIN NULL; END $$",
    );
    // a MySQL name no user made is still refused
    refuses_at_parse(
        &mut s,
        &[(
            "SELECT 'x' COLLATE utf8mb4_general_ci",
            "utf8mb4_general_ci",
            12,
        )],
    );
}
