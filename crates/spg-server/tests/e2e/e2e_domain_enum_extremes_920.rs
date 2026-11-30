//! 9.2.0 — two answers C71da left: `max` and `min` of a domain over an
//! enum are refused, as PostgreSQL 18.6 refuses them (its min and max take
//! `anyenum`, which a domain does not match), where SPG answered by the
//! enum; and `DISTINCT ON (v::text)` over a text `v` matches `ORDER BY v`,
//! a cast to the type an operand already has being the operand itself.
//!
//! `max` and `min` over a window compare as the aggregates do, by an
//! enum's member order and the argument's collation, the database's for a
//! column that declares none; SPG compared bytes, and `max(v) OVER ()` in an
//! en_US database answered `c` where PostgreSQL answers `D`. Their result
//! is of the enum; `max(name)` is text and `max(cidr)` an inet.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_domain_over_an_enum_has_no_extremes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')",
        "CREATE DOMAIN md AS mood",
        "CREATE TABLE td (d md, m mood, v text)",
        "INSERT INTO td VALUES ('happy', 'happy', 'x'), ('sad', 'sad', 'y'), ('ok', 'ok', 'x')",
        "CREATE DOMAIN ti AS int",
        "CREATE TABLE tti (x ti)",
        "INSERT INTO tti VALUES (3), (5)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, f) in [
        ("SELECT max(d) FROM td", "max"),
        ("SELECT min(d) FROM td", "min"),
        ("SELECT max(d) OVER () FROM td LIMIT 1", "max"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42883"), "{sql}");
        let missing = format!("function {f}(md) does not exist");
        assert_eq!(field(&e.body, b'M'), Some(missing), "{sql}");
        let hint = "No function matches the given name and argument types. \
                    You might need to add explicit type casts.";
        assert_eq!(field(&e.body, b'H').as_deref(), Some(hint), "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), Some("8"), "{sql}");
    }
    for (sql, want) in [
        ("SELECT max(d::mood), min(d::mood) FROM td", "happy|sad\n"),
        ("SELECT max(m), min(m) FROM td", "happy|sad\n"),
        ("SELECT max(x), sum(x) FROM tti", "5|8\n"),
        (
            "SELECT DISTINCT ON (v::text) v, m FROM td ORDER BY 1, 2",
            "x|ok\ny|sad\n",
        ),
        (
            "SELECT DISTINCT ON (v::text) v FROM td ORDER BY v",
            "x\ny\n",
        ),
        (
            "SELECT DISTINCT ON (v) v FROM td ORDER BY v::text",
            "x\ny\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_window_s_extremes_compare_as_the_aggregates_do() {
    let dir = unique_dir();
    let (raw, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .with_pgwire()
        .spawn();
    let _guard = crate::common::ChildGuard(raw);
    let mut s = crate::e2e_error_position_900::open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TYPE mood AS ENUM ('b', 'a')",
        "CREATE TABLE ww (i int, v text, c text COLLATE \"C\", e mood, n name, ci cidr)",
        "INSERT INTO ww VALUES (1, 'a', 'a', 'b', 'n', '10.0.0.0/8'), \
         (2, 'B', 'B', 'a', 'm', '10.1.0.0/32'), (3, 'c', 'c', 'b', 'o', NULL), \
         (4, 'D', 'D', NULL, NULL, NULL)",
    ] {
        ok(&mut s, sql);
    }
    // each as PostgreSQL 18.6 answers it
    for (sql, want) in [
        (
            "SELECT i, max(v) OVER (), min(v) OVER (order by i rows 1 preceding), \
             max(c) OVER (), max(e) OVER (), min(e) OVER (order by i) FROM ww ORDER BY i",
            "1|D|a|c|a|b\n2|D|a|c|a|b\n3|D|B|c|a|b\n4|D|c|c|a|b\n",
        ),
        (
            "SELECT max(ci) OVER (), max(e) OVER () > 'b' FROM ww LIMIT 1",
            "10.1.0.0|t\n",
        ),
        (
            "SELECT pg_typeof(max(e) OVER ()), pg_typeof(max(ci) OVER ()) FROM ww LIMIT 1",
            "mood|inet\n",
        ),
        (
            "SELECT max(e), pg_typeof(max(e)), pg_typeof(max(n)), max(ci), pg_typeof(max(ci)) FROM ww",
            "a|mood|text|10.1.0.0|inet\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    // and are described so: inet, text, and the enum grouped or not
    let oids = |s: &mut _, sql: &str| -> Vec<u32> {
        let cols = crate::e2e_array_type_oids_v7400::row_description(s, sql);
        cols.into_iter().map(|c| c.1).collect()
    };
    let mood = oids(&mut s, "SELECT e FROM ww")[0];
    let sql = "SELECT max(ci), max(n), max(e), (SELECT max(e) FROM ww) FROM ww";
    assert_eq!(oids(&mut s, sql), [869, 25, mood, mood]);
    let described = crate::e2e_from_item_describe_wire_v7410::describe_and_run(&mut s, sql, &[]);
    assert_eq!(described.oids, [869, 25, mood, mood], "described");
    assert_eq!(
        oids(&mut s, "SELECT i % 2, max(e) FROM ww GROUP BY i % 2"),
        [23, mood]
    );
}
