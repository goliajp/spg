//! 9.2.0 — a column qualified by the name of a table the statement holds
//! under an alias.
//!
//! `SELECT lj.id FROM lj m` said "missing FROM-clause entry", with no
//! caret. PostgreSQL 18.6 names the reference invalid and suggests the
//! alias, pointing at the reference, in a SELECT, a subquery, an UPDATE
//! and a DELETE, and for a CTE named under an alias.
//!
//! And beside a derived table, a qualifier that names no FROM item read the
//! derived table's column of the same name (`… FROM (SELECT * FROM lj) x
//! WHERE lj.id = 1` answered); it is refused before any row is read.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn a_table_held_under_an_alias_is_suggested() {
    let dir = common::tmp_base().join(format!("spg-e2e-alias-ref-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE lj (id int)");
    run(&mut s, "CREATE SCHEMA s");
    run(&mut s, "CREATE TABLE s.p (id int)");
    let invalid = |t: &str| format!("invalid reference to FROM-clause entry for table \"{t}\"");
    let missing = |t: &str| format!("missing FROM-clause entry for table \"{t}\"");
    for (sql, msg, at_text) in [
        ("SELECT lj.id FROM lj m", invalid("lj"), "lj.id"),
        ("SELECT s.p.id FROM s.p AS x", invalid("p"), "s.p.id"),
        // a written `public.`, which the table's key does not carry
        (
            "SELECT public.lj.id FROM public.lj m",
            invalid("lj"),
            "public.lj.id",
        ),
        (
            "SELECT public.lj.id FROM lj m",
            invalid("lj"),
            "public.lj.id",
        ),
        ("SELECT p.id FROM s.p AS x", missing("p"), "p.id"),
        // a qualified star is pointed at where its qualified name starts
        ("SELECT nosuch.lj.* FROM lj m", missing("lj"), "nosuch.lj.*"),
        (
            "SELECT m.id FROM lj m WHERE lj.id = 1",
            invalid("lj"),
            "lj.id",
        ),
        ("SELECT lj.id FROM lj m, lj n", invalid("lj"), "lj.id"),
        ("SELECT (SELECT lj.id) FROM lj m", invalid("lj"), "lj.id"),
        (
            "UPDATE lj m SET id = 1 WHERE lj.id = 2",
            invalid("lj"),
            "lj.id",
        ),
        ("DELETE FROM lj m WHERE lj.id = 1", invalid("lj"), "lj.id"),
        (
            "WITH c AS (SELECT * FROM lj) SELECT c.id FROM c k",
            invalid("c"),
            "c.id",
        ),
    ] {
        let (code, got, pos) = refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), got.as_str()),
            ("42P01", msg.as_str()),
            "{sql}"
        );
        assert_eq!(pos, Some(at(sql, at_text)), "{sql}");
    }
}

#[test]
fn a_qualifier_that_names_no_from_item_is_refused() {
    let dir = common::tmp_base().join(format!("spg-e2e-derived-qual-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE lj (id int)");
    for (sql, q) in [
        (
            "SELECT x.id FROM (SELECT * FROM lj) x WHERE lj.id = 1",
            "lj",
        ),
        (
            "SELECT x.* FROM (SELECT * FROM lj) x WHERE lj.id IS NULL",
            "lj",
        ),
        (
            "SELECT x.id FROM (SELECT * FROM lj) x WHERE lj.id IN (1)",
            "lj",
        ),
        (
            "SELECT x.id FROM (VALUES (1)) x(id) WHERE foo.id = 1",
            "foo",
        ),
        (
            "SELECT g FROM generate_series(1,2) g WHERE generate_series.g > 1",
            "generate_series",
        ),
    ] {
        let (code, msg, pos) = refused(&mut s, sql);
        let want = format!("missing FROM-clause entry for table \"{q}\"");
        assert_eq!(
            (code.as_str(), msg.as_str()),
            ("42P01", want.as_str()),
            "{sql}"
        );
        assert_eq!(pos, Some(at(sql, &format!("{q}."))), "{sql}");
    }
    run(&mut s, "INSERT INTO lj VALUES (1), (2)");
    // what a derived table does name still answers
    for (sql, want) in [
        (
            "SELECT string_agg(x.id::text || '/' || y.id::text, ',' ORDER BY x.id) \
             FROM (SELECT * FROM lj) x JOIN (SELECT * FROM lj) y ON x.id = y.id",
            "1/1,2/2",
        ),
        (
            "SELECT string_agg(x.id::text, ',' ORDER BY x.id) FROM (SELECT * FROM lj) x \
             JOIN lj ON lj.id = x.id",
            "1,2",
        ),
        (
            "SELECT string_agg(x.id::text, ',' ORDER BY x.id) FROM (SELECT * FROM lj) x \
             WHERE EXISTS (SELECT 1 FROM lj WHERE lj.id = x.id)",
            "1,2",
        ),
        (
            "SELECT string_agg(o.id::text || '/' || s.n::text, ',' ORDER BY o.id) \
             FROM lj o, LATERAL (SELECT o.id * 10 AS n) s",
            "1/10,2/20",
        ),
        ("SELECT g.g FROM generate_series(1,2) g WHERE g.g > 1", "2"),
        ("SELECT u.u FROM unnest(ARRAY[1,2]) u WHERE u.u = 2", "2"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}
