//! 9.2.0 — a message of several statements is parsed before any of it
//! runs: a syntax error in the last left what the ones before a COMMIT had
//! written. Errors are placed in the whole message, COPY runs where it
//! stands, and a failed block still names a syntax error. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_copy_903::run;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{query, refused, refused_at_parse};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn at(sql: &str, needle: &str) -> Option<String> {
    let before = &sql[..sql.rfind(needle).unwrap()];
    Some((before.chars().count() + 1).to_string())
}

#[test]
fn nothing_runs_before_a_syntax_error() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE m (i int)");
    for (sql, needle) in [
        (
            "INSERT INTO m VALUES (1); COMMIT; INSERT INTO m VALUES (2); selct 1",
            "selct",
        ),
        ("BEGIN; INSERT INTO m VALUES (3); selct 1; COMMIT", "selct"),
        ("SELECT 'é'; COPY m TO stdout; SHOW ALL; selct", "selct"),
        ("BEGIN; SELECT 1/0; selct 2; ROLLBACK", "selct"),
        ("INSERT INTO m VALUES (4); SELECT 1 FROM;", ";"),
        ("SELECT 1; SELECT $$a", "$$a"),
    ] {
        let (code, message, position) = refused(&mut s, sql);
        assert!(
            message.contains(&format!("at or near \"{needle}")),
            "{message}"
        );
        assert_eq!(
            (code.as_str(), position),
            ("42601", at(sql, needle)),
            "{sql}"
        );
        assert_eq!(one(&mut s, "SELECT count(*) FROM m"), "0", "{sql}");
    }
}

#[test]
fn an_error_is_placed_in_the_message() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE m (i int)");
    for sql in [
        "INSERT INTO m VALUES (5); SELECT nosuch",
        "SELECT E'a\\';b'; SELECT 'é', nosuch",
        "   SELECT nosuch",
        "\n\n SELECT 1; SELECT i, nosuch FROM m",
        "/* c */ SELECT nosuch",
    ] {
        let (_, _, position) = refused(&mut s, sql);
        assert_eq!(position, at(sql, "nosuch"), "{sql}");
    }
    // and one of the next message in its own
    refused(&mut s, "SELECT 1; SELECT nosuch");
    let (_, position) = refused_at_parse(&mut s, "selct");
    assert_eq!(position.as_deref(), Some("1"));
    let (_, _, position) = refused(&mut s, "SELECT nosuch");
    assert_eq!(position.as_deref(), Some("8"));
    assert_eq!(one(&mut s, "SELECT count(*) FROM m"), "0");
}

#[test]
fn a_failed_block_names_a_syntax_error() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "BEGIN");
    for (sql, code) in [
        ("selct 1", "42601"),
        ("selct 2", "42601"),
        ("SELECT 1", "25P02"),
        ("SELECT nosuch", "25P02"),
        ("SELECT 1 FROM", "42601"),
        ("SELECT 1; selct 3", "42601"),
        ("SELECT interval 'zz'", "25P02"),
        ("COPY pg_class TO stdout; SELECT 1", "25P02"),
    ] {
        assert_eq!(refused(&mut s, sql).0, code, "{sql}");
    }
    let types: String = query(&mut s, " ; -- nothing\n;")
        .iter()
        .map(|m| m.ty as char)
        .collect();
    assert!(!types.contains('E'), "{types}");
    ok(&mut s, "ROLLBACK");
}

#[test]
fn copy_runs_where_it_stands() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE m (i int, t text)");
    let sql = "INSERT INTO m VALUES (3, 'c'); COPY m FROM stdin; SELECT count(*) FROM m; \
               COPY m TO stdout; SELECT 9";
    let got = run(&mut s, sql, "1\ta\n2\tb\n");
    assert_eq!(got.rows, "3\n9\n");
    assert_eq!(got.data, "3\tc\n1\ta\n2\tb\n");
    // one that fails takes the rest with it
    run(
        &mut s,
        "INSERT INTO m VALUES (4, 'd'); COPY m FROM stdin; SELECT 1",
        "bad\tx\n",
    );
    run(&mut s, "COPY m FROM stdin; SELECT nosuch", "7\tx\n");
    run(
        &mut s,
        "INSERT INTO m VALUES (5, 'e'); COPY nosuch TO stdout; SELECT 1",
        "",
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM m"), "3");
}

#[test]
fn a_script_s_own_block_is_not_one_to_end() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, notices) in [
        ("SELECT 1; COMMIT; COMMIT; SELECT 2", 2),
        ("SELECT 1; ROLLBACK; SELECT 2", 1),
        ("SELECT 1; BEGIN; COMMIT; SELECT 2", 0),
        ("SELECT 1; SELECT 2", 0),
    ] {
        let got = query(&mut s, sql).iter().filter(|m| m.ty == b'N').count();
        assert_eq!(got, notices, "{sql}");
    }
    let (code, ..) = refused(&mut s, "BEGIN; SELECT 1; COMMIT; VACUUM");
    assert_eq!(code, "25001");
}
