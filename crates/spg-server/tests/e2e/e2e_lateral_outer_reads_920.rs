//! 9.2.0 — a LATERAL subquery with a FROM of its own reads the row to its
//! left by a bare name, in a nested subquery or WITH query, as a whole row
//! and as `l.*`, as on PostgreSQL 18.6. SPG spliced the left row in only
//! by a qualified name, or a bare one where the body had no FROM, and
//! failed with `column "k" does not exist`, `missing FROM-clause entry`
//! or `subquery reached row eval`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_lateral_subquery_reads_the_left_row_by_any_spelling() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table l(k int, s text)");
    ok(&mut s, "insert into l values (1,'a'),(2,'b'),(3,'c')");
    ok(&mut s, "create table big(v int)");
    ok(&mut s, "insert into big values (1),(2),(3),(4)");
    let same = vec!["1|1", "2|2", "3|3"];
    let tens = vec!["1|10", "2|20", "3|30"];
    for (sql, want) in [
        (
            "select k, x.* from l, lateral (select v from big where v = k) x order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l, lateral (select count(*) c from big where v <= k) x \
             order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l join lateral (select v from big where v = k + 1) x on true \
             order by 1, 2",
            vec!["1|2", "2|3", "3|4"],
        ),
        (
            "select k, x.* from l, lateral (select v from big where v = (select k)) x \
             order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l, lateral (select v from big \
             where exists (select 1 where v = l.k)) x order by 1, 2",
            same.clone(),
        ),
        (
            "select k, x.* from l, lateral (select (select k * 10) z) x order by 1, 2",
            tens.clone(),
        ),
        (
            "select k, x.* from l, lateral (with w as (select (select l.k * 10) z) \
             select z from w) x order by 1, 2",
            tens,
        ),
        (
            "select k, x.* from l, lateral (with w as (select v from big) \
             select count(*) c from w where v <= k) x order by 1, 2",
            same,
        ),
        (
            "select x.* from l, lateral (select l, v from big where v = 1) x order by 1",
            vec!["(1,a)|1", "(2,b)|1", "(3,c)|1"],
        ),
        (
            "select x.* from l, lateral (select l.*, 1 z) x order by 1",
            vec!["1|a|1", "2|b|1", "3|c|1"],
        ),
        (
            "select x.* from l, lateral (select l.*, v from big where v = 1) x order by 1",
            vec!["1|a|1", "2|b|1", "3|c|1"],
        ),
        (
            "select x.k, x.s, x.v from l, lateral (select l.*, v from big where v = k) x \
             order by 1",
            vec!["1|a|1", "2|b|2", "3|c|3"],
        ),
        (
            "select x.* from l, lateral (with w as (select l.*) select * from w) x order by 1",
            vec!["1|a", "2|b", "3|c"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    let (code, msg, position) = refused(
        &mut s,
        "select k, x.* from l, lateral (select l.*) x order by 1",
    );
    assert_eq!(code, "42702");
    assert_eq!(msg, "column reference \"k\" is ambiguous");
    assert_eq!(position.as_deref(), Some("8"));
}

/// A derived table not marked LATERAL reads no FROM item before it: SPG
/// ran every derived table as LATERAL. A function call in FROM, and a
/// derived table reading an enclosing query, may.
#[test]
fn an_unmarked_derived_table_cannot_read_the_items_before_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "insert into t values (1,10),(2,20)");
    ok(&mut s, "create table u(a int)");
    ok(&mut s, "create table e(k int)");
    ok(&mut s, "create table w(k int, s text)");
    ok(&mut s, "insert into w values (1,'ab'),(2,'ba')");
    let entry = |t: &str| {
        (
            "42P01",
            format!("invalid reference to FROM-clause entry for table \"{t}\""),
            format!(
                "There is an entry for table \"{t}\", but it cannot be referenced from this \
                 part of the query."
            ),
            Some("To reference that table, you must mark this subquery with LATERAL."),
        )
    };
    let column = |c: &str| {
        (
            "42703",
            format!("column \"{c}\" does not exist"),
            format!(
                "There is a column named \"{c}\" in table \"t\", but it cannot be referenced \
                 from this part of the query."
            ),
            Some("To reference that column, you must mark this subquery with LATERAL."),
        )
    };
    let no_hint =
        |(c, m, d, _): (&'static str, String, String, Option<&'static str>)| (c, m, d, None);
    for (sql, (code, msg, detail, hint), at) in [
        ("select * from t, (select t.v) x", entry("t"), "26"),
        ("select * from t, (select v) x", column("v"), "26"),
        ("select * from t, (select max(t.v)) x", entry("t"), "30"),
        (
            "select * from t join (select t.v) x on true",
            entry("t"),
            "30",
        ),
        (
            "select * from t, (select * from (select t.v) y) x",
            entry("t"),
            "41",
        ),
        (
            "select * from t, (select a from u where a = k) x",
            column("k"),
            "45",
        ),
        ("select * from t, (values (t.v)) x(z)", entry("t"), "27"),
        (
            "select * from t, (select 1 a where exists (select 1 where t.k = 1)) x",
            entry("t"),
            "59",
        ),
        ("select * from t a, (select a.v) x", entry("a"), "28"),
        // a nested statement's own items, refused though it never runs
        (
            "select (select e.k from u, (select u.a) x limit 1) from e",
            entry("u"),
            "36",
        ),
        // in a FROM call's argument, with no HINT
        (
            "select * from t, (select * from generate_series(1, t.k) g) x",
            no_hint(entry("t")),
            "52",
        ),
        (
            "select * from t, (select * from generate_series(1, k) g) x",
            no_hint(column("k")),
            "52",
        ),
        (
            "select * from t, (select (select 1 from generate_series(1, t.k) limit 1) z) x",
            no_hint(entry("t")),
            "60",
        ),
        (
            "select * from t, (select * from generate_series(1, 2) g, (select t.k) y) x",
            entry("t"),
            "66",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M'), Some(msg), "{sql}");
        assert_eq!(field(&e.body, b'D'), Some(detail), "{sql}");
        assert_eq!(field(&e.body, b'H').as_deref(), hint, "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), Some(at), "{sql}");
    }
    for (sql, want) in [
        (
            "select k, g from t, generate_series(1, t.k) g order by 1, 2",
            vec!["1|1", "2|1", "2|2"],
        ),
        (
            "select (select x.a from (select t.v a) x) from t order by 1",
            vec!["10", "20"],
        ),
        (
            "select k, x from w, abs(w.k) x order by 1",
            vec!["1|1", "2|2"],
        ),
        (
            "select k, m from w, regexp_matches(w.s, 'a') m order by 1",
            vec!["1|{a}", "2|{a}"],
        ),
        (
            "select k, r.a from w, json_to_record(json_build_object('a', w.k)) as r(a int) \
             order by 1",
            vec!["1|1", "2|2"],
        ),
        (
            "select k, e.key, e.value from w, \
             lateral jsonb_each_text(jsonb_build_object('a', w.k)) e order by 1",
            vec!["1|a|1", "2|a|2"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
