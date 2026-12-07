//! 9.2.0 — a partition may list its columns in an order of its own, as
//! PostgreSQL 18.6 lets one attached, whose values these are: what reads
//! or writes it through its parent finds each column by its name. A row
//! inserted through the parent takes the parent's defaults, and RETURNING
//! and ON CONFLICT name it by the parent.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn partition_keys_use_their_own_relation_oids() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA typed",
        "CREATE TABLE public.parent (b int) PARTITION BY RANGE (b)",
        "CREATE TABLE typed.parent (a int, b int) PARTITION BY RANGE (a,b)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        run(
            &mut e,
            "SELECT n.nspname, p.partattrs::text FROM pg_partitioned_table p
             JOIN pg_class c ON c.oid = p.partrelid
             JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE c.relname = 'parent' ORDER BY 1,2"
        ),
        "public|1\ntyped|1 2"
    );
}

#[test]
fn partition_key_dependencies_follow_catalog_attnums() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA parts",
        "CREATE TABLE parts.parent (pad int, a int, b int) PARTITION BY RANGE (a,b)",
        "ALTER TABLE parts.parent DROP COLUMN pad",
        "CREATE TABLE parts.child PARTITION OF parts.parent
         FOR VALUES FROM (0,0) TO (10,10) PARTITION BY LIST (b)",
        "CREATE TABLE parts.leaf PARTITION OF parts.child FOR VALUES IN (3)",
        "CREATE TABLE parts.plain (a int, b int)",
    ] {
        e.execute(sql).unwrap();
    }
    let sql = "SELECT c.relname, a.attname, d.objsubid
               FROM pg_depend d JOIN pg_class c ON c.oid = d.objid
               JOIN pg_namespace n ON n.oid = c.relnamespace
               JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = d.objsubid
               WHERE d.classid = 'pg_class'::regclass AND d.refclassid = 'pg_class'::regclass
               AND d.objid = d.refobjid AND d.refobjsubid = 0 AND d.deptype = 'i'
               AND n.nspname = 'parts' ORDER BY 1,3";
    assert_eq!(run(&mut e, sql), "child|b|2\nparent|a|2\nparent|b|3");
    e.execute("ALTER TABLE parts.parent RENAME COLUMN b TO renamed")
        .unwrap();
    assert_eq!(
        run(&mut e, sql),
        "child|renamed|2\nparent|a|2\nparent|renamed|3"
    );
}

#[test]
fn a_partition_in_its_own_order() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table p (k int, v text, w bigint default 7) partition by list (k)",
            "",
        ),
        ("create table p1 (w bigint default 9, v text, k int)", ""),
        ("insert into p1 values (1, 'pre', 1)", ""),
        ("alter table p attach partition p1 for values in (1)", ""),
        ("create table p2 partition of p for values in (2)", ""),
        ("create table p3 (v text, k int, w bigint)", ""),
        ("insert into p3 values ('bad', 1, 1)", ""),
        (
            "alter table p attach partition p3 for values in (3)",
            "ERROR:  23514: partition constraint of relation \"p3\" is violated by some row",
        ),
        ("delete from p3", ""),
        ("alter table p attach partition p3 for values in (3)", ""),
        (
            "insert into p values (1, 'a', 10), (2, 'b', 20), (3, 'c', 30)",
            "",
        ),
        ("insert into p (k, v) values (1, 'd')", ""),
        ("insert into p values (1, 'r', 11) returning *", "1|r|11"),
        (
            "insert into p (v, k) values ('s', 3) returning *, p",
            "3|s|7|(3,s,7)",
        ),
        (
            "select tableoid::regclass, * from p order by k, v",
            "p1|1|a|10\np1|1|d|7\np1|1|pre|1\np1|1|r|11\np2|2|b|20\np3|3|c|30\np3|3|s|7",
        ),
        (
            "select * from p1 order by v",
            "10|a|1\n7|d|1\n1|pre|1\n11|r|1",
        ),
        ("select * from p3 order by v", "c|3|30\ns|3|7"),
        (
            "select v, w from p where k = 1 order by v",
            "a|10\nd|7\npre|1\nr|11",
        ),
        (
            "insert into p1 values (5, 'x', 2)",
            "ERROR:  23514: new row for relation \"p1\" violates partition constraint\nDETAIL:  Failing row contains (5, x, 2).",
        ),
        (
            "insert into p1 (k, v) values (2, 'y')",
            "ERROR:  23514: new row for relation \"p1\" violates partition constraint\nDETAIL:  Failing row contains (9, y, 2).",
        ),
        ("insert into p1 values (6, 'ok1', 1) returning *", "6|ok1|1"),
        (
            "update p set v = v || '!' where k = 1 returning *",
            "1|pre!|1\n1|a!|10\n1|d!|7\n1|r!|11\n1|ok1!|6",
        ),
        (
            "update p set w = w + 1 where k = 3 returning p.*",
            "3|c|31\n3|s|8",
        ),
        ("delete from p where v = 'd!' returning *", "1|d!|7"),
        (
            "update p set k = 3 where v = 'a!' returning tableoid::regclass, *",
            "p3|3|a!|10",
        ),
        (
            "update p set k = 1 where v = 'c' returning tableoid::regclass, *",
            "p1|1|c|31",
        ),
        (
            "select tableoid::regclass, * from p order by k, v",
            "p1|1|c|31\np1|1|ok1!|6\np1|1|pre!|1\np1|1|r!|11\np2|2|b|20\np3|3|a!|10\np3|3|s|8",
        ),
        (
            "insert into p values (1, 'r', 0) on conflict do nothing returning *",
            "1|r|0",
        ),
        ("create unique index on p (k, v)", ""),
        (
            "insert into p values (1, 'r', 0) on conflict (k, v) do update set w = excluded.w + p.w returning *",
            "1|r|0",
        ),
        (
            "select * from p1 order by v",
            "31|c|1\n6|ok1!|1\n1|pre!|1\n0|r|1\n11|r!|1",
        ),
        ("select * from p3 order by v", "a!|3|10\ns|3|8"),
        ("alter table p add column z int default 4", ""),
        (
            "select * from p1 order by v limit 2",
            "31|c|1|4\n6|ok1!|1|4",
        ),
        ("insert into p values (3, 'z', 1, 44)", ""),
        ("select * from p3 where v = 'z'", "z|3|1|44"),
        ("alter table p drop column w", ""),
        ("select * from p1 order by v limit 2", "c|1|4\nok1!|1|4"),
        (
            "select * from p order by k, v limit 3",
            "1|c|4\n1|ok1!|4\n1|pre!|4",
        ),
        ("alter table p detach partition p3", ""),
        ("select * from p3 order by v limit 2", "a!|3|4\ns|3|4"),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_row_routed_is_the_parents() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table p (k int, v text, w bigint default 7) partition by list (k)",
            "",
        ),
        ("create table p1 (k int, v text, w bigint default 9)", ""),
        ("alter table p attach partition p1 for values in (1)", ""),
        ("create table p3 partition of p for values in (3)", ""),
        (
            "insert into p (v, k) values ('s', 3) returning *, p",
            "3|s|7|(3,s,7)",
        ),
        ("insert into p (k, v) values (1, 'd') returning *", "1|d|7"),
        ("create unique index on p (k, v)", ""),
        ("insert into p values (1, 'r', 0)", ""),
        (
            "insert into p values (1, 'r', 0) on conflict (k, v) do update set w = excluded.w + p.w + 1 returning *",
            "1|r|1",
        ),
        ("select * from p order by k, v", "1|d|7\n1|r|1\n3|s|7"),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
#[test]
fn a_parent_s_key_holds_in_a_partition_in_its_own_order() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table q (k int primary key, v text default 'dv') partition by list (k)",
            "",
        ),
        ("create table q1 (v text, k int not null)", ""),
        ("insert into q1 values ('pre', 1)", ""),
        ("alter table q attach partition q1 for values in (1, 2)", ""),
        (
            "insert into q values (1, 'a')",
            "ERROR:  23505: duplicate key value violates unique constraint \"q1_pkey\"\nDETAIL:  Key (k)=(1) already exists.",
        ),
        (
            "insert into q values (2, 'x') on conflict (k) do nothing",
            "",
        ),
        ("delete from q where v = 'x'", ""),
        ("insert into q values (2, default) returning *", "2|dv"),
        (
            "insert into q1 values ('c', 1)",
            "ERROR:  23505: duplicate key value violates unique constraint \"q1_pkey\"\nDETAIL:  Key (k)=(1) already exists.",
        ),
        (
            "insert into q1 values ('d', 5)",
            "ERROR:  23514: new row for relation \"q1\" violates partition constraint\nDETAIL:  Failing row contains (d, 5).",
        ),
        ("select * from q order by k", "1|pre\n2|dv"),
    ];
    for (sql, want) in cases {
        // the engine names the table its key is on; the wire drops it
        let got = run(&mut e, sql).replace(" on table \"q1\"", "");
        assert_eq!(got, want, "{sql}");
    }
}
