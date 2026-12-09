//! 9.2.0 — a keyword written after a dot names a column, reserved ones
//! included (`t.order`, `x.select`), as PostgreSQL 18.6 reads it; an ON
//! CONFLICT target written that way bare is a syntax error at the token
//! after the name, and a target no index answers is 42P10.

use crate::common;
use crate::e2e_error_position_900::{at, open, query, refused, refused_at_parse, run};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> usize {
    let msgs = query(s, sql);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
    msgs.iter().filter(|m| m.ty == b'D').count()
}

#[test]
fn a_keyword_after_a_dot_names_a_column() {
    let dir = common::tmp_base().join(format!("spg-e2e-kwattr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE TABLE t (id int PRIMARY KEY, \"order\" int UNIQUE, \"user\" int UNIQUE, \
         \"from\" int, \"select\" int)",
    );
    run(&mut s, "INSERT INTO t VALUES (1, 2, 3, 4, 5)");
    for sql in [
        "SELECT t.order, t.from, t.select FROM t",
        "SELECT x.order FROM t x WHERE x.order > 0 ORDER BY x.order",
        "SELECT public.t.order FROM t",
        "UPDATE t SET id = id WHERE t.order > 0 RETURNING t.order",
    ] {
        assert_eq!(rows(&mut s, sql), 1, "{sql}");
    }
    let (code, msg, pos) = refused(&mut s, "SELECT t.all FROM t");
    assert_eq!(
        (code.as_str(), msg.as_str(), pos.as_deref()),
        ("42703", "column t.all does not exist", Some("8"))
    );

    // a bare qualified name in the target starts a call: the error is at what follows it
    for (sql, after) in [
        (
            "INSERT INTO t (id, \"order\") VALUES (1, 1) ON CONFLICT (t.order) DO NOTHING",
            ") DO",
        ),
        (
            "INSERT INTO t (id, \"order\") VALUES (1, 1) ON CONFLICT (t.order COLLATE \"C\") \
             DO NOTHING",
            "COLLATE",
        ),
        (
            "INSERT INTO t AS x (id, \"order\") VALUES (1, 1) ON CONFLICT (x.order) DO NOTHING",
            ") DO",
        ),
    ] {
        let (code, msg, pos) = refused(&mut s, sql);
        assert_eq!(code, "42601", "{sql}");
        assert!(msg.starts_with("syntax error at or near"), "{sql}: {msg}");
        assert_eq!(pos, Some(at(sql, after)), "{sql}");
        assert_eq!(
            refused_at_parse(&mut s, sql),
            ("42601".to_string(), Some(at(sql, after))),
            "{sql}"
        );
    }
    run(
        &mut s,
        "INSERT INTO t (id, \"order\") VALUES (1, 2) ON CONFLICT ((t.order)) DO NOTHING",
    );
    for sql in [
        "INSERT INTO t (id, \"order\") VALUES (9, 9) ON CONFLICT ((t.order + 1)) DO NOTHING",
        "INSERT INTO t (id, \"user\") VALUES (9, 9) ON CONFLICT (user) DO NOTHING",
    ] {
        let (code, msg, pos) = refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), msg.as_str(), pos),
            (
                "42P10",
                "there is no unique or exclusion constraint matching the ON CONFLICT specification",
                None
            ),
            "{sql}"
        );
    }
}
