//! 9.2.0 — the built-in `sum` or `avg` over a type it does not take is
//! refused under the call's name, as PostgreSQL 18.6 refuses it; SPG
//! carried no position for it.
//!
//! An aggregate's result is of the aggregate's declared type, with no type
//! modifier: `sum`, `avg`, `max` and `min` over `numeric(5,2)` are
//! `numeric`, `max(varchar(5))` is `text` and `min(char(3))` `bpchar`,
//! grouped, over a window or in a subquery. SPG kept the column's modifier,
//! so a client reading the typmod fixed the result to two digits.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn a_sum_of_a_type_it_does_not_take_points_at_the_call() {
    let dir = common::tmp_base().join(format!("spg-e2e-sum-pos-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE zd (s text)");
    for (sql, needle, code, want) in [
        (
            "SELECT 1, sum(s) FROM zd",
            "sum(",
            "42883",
            "function sum(text) does not exist",
        ),
        (
            "SELECT 1, sum('1')",
            "sum(",
            "42725",
            "function sum(unknown) is not unique",
        ),
    ] {
        let (got_code, msg, pos) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), msg.as_str()), (code, want), "{sql}");
        assert_eq!(pos.as_deref(), Some(at(sql, needle).as_str()), "{sql}");
    }
}

#[test]
fn an_aggregate_is_of_its_declared_type_with_no_modifier() {
    use crate::e2e_array_type_oids_v7400::row_fields;
    use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, server};
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    describe_and_run(
        &mut s,
        "CREATE TABLE n (d numeric(5,2), v varchar(5), c char(3), g int, t timestamp(2))",
        &[],
    );
    describe_and_run(
        &mut s,
        "INSERT INTO n VALUES (1.5, 'x', 'y', 1, now())",
        &[],
    );
    let (numeric, text, bpchar) = ((1700, -1), (25, -1), (1042, -1));
    for sql in [
        "SELECT sum(d), avg(d), max(d), min(d), max(v), min(c) FROM n",
        "SELECT sum(d), avg(d), max(d), min(d), max(v), min(c) FROM n GROUP BY g",
        "SELECT sum(d) OVER (), avg(d) OVER (), max(d) OVER (), min(d) OVER (), \
         max(v) OVER (), min(c) OVER () FROM n",
    ] {
        let want = [numeric, numeric, numeric, numeric, text, bpchar];
        let run: Vec<(u32, i32)> = row_fields(&mut s, sql)
            .into_iter()
            .map(|c| (c.1, c.2))
            .collect();
        assert_eq!(run, want, "{sql}");
        let described = describe_and_run(&mut s, sql, &[]);
        let described: Vec<(u32, i32)> =
            described.oids.into_iter().zip(described.typmods).collect();
        assert_eq!(described, want, "described: {sql}");
    }
    // a subquery's aggregate too, where a subquery's column keeps its modifier
    let sql = "SELECT (SELECT max(d) FROM n), (SELECT d FROM n), (SELECT v FROM n), \
               (SELECT c FROM n), (SELECT t FROM n)";
    let run: Vec<(u32, i32)> = row_fields(&mut s, sql)
        .into_iter()
        .map(|c| (c.1, c.2))
        .collect();
    let typmod = |m: i32| m + 4;
    let want = [
        numeric,
        (1700, typmod(5 << 16 | 2)),
        (1043, typmod(5)),
        (1042, typmod(3)),
        (1114, 2),
    ];
    assert_eq!(run, want);
    describe_and_run(
        &mut s,
        "CREATE TABLE x AS SELECT max(d) AS a, max(v) AS b FROM n",
        &[],
    );
    let got = describe_and_run(
        &mut s,
        "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
         WHERE attrelid = 'x'::regclass AND attnum > 0 ORDER BY attnum",
        &[],
    );
    assert_eq!(got.rows, ["numeric", "text"]);
}
