//! 9.2.0 — MERGE into a partitioned table or an inheritance parent reads
//! their rows: it matched none, so every source row was inserted again.
//! A row an UPDATE gives another partition's key moves there. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn merge_reads_the_partitions_and_children() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table p (k int, v text, w int) partition by list (k)",
            "",
        ),
        ("create table p1 partition of p for values in (1)", ""),
        ("create table p2 partition of p for values in (2)", ""),
        ("insert into p values (1, 'a', 1), (2, 'b', 2)", ""),
        (
            "merge into p using (values (1, 'a'), (2, 'zz')) s(k, v) on p.k = s.k and p.v = s.v when matched then update set w = w + 10 when not matched then insert values (s.k, s.v, 0) returning merge_action(), tableoid::regclass, p.*",
            "UPDATE|p1|1|a|11\nINSERT|p2|2|zz|0",
        ),
        (
            "merge into p using (values (1)) s(k) on p.k = s.k when matched then update set k = 2 returning *",
            "1|2|a|11",
        ),
        (
            "merge into p using (values (2, 'b')) s(k, v) on p.v = s.v when matched then delete returning *",
            "2|b|2|b|2",
        ),
        (
            "merge into p t using (select 3 as k) s on t.k = s.k when not matched then insert values (s.k, 'n', 3)",
            "ERROR:  23514: no partition of relation \"p\" found for row\nDETAIL:  Partition key of the failing row contains (k) = (3).",
        ),
        (
            "select tableoid::regclass, * from p order by k, v",
            "p2|2|a|11\np2|2|zz|0",
        ),
        ("create table h (k int, v text)", ""),
        ("create table h1 () inherits (h)", ""),
        ("insert into h values (1, 'h')", ""),
        ("insert into h1 values (1, 'h1')", ""),
        (
            "merge into h using (values (1)) s(k) on h.k = s.k when matched then update set v = v || '!' returning tableoid::regclass, *",
            "h|1|1|h!\nh1|1|1|h1!",
        ),
        (
            "select tableoid::regclass, * from h order by v",
            "h|1|h!\nh1|1|h1!",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn merge_moves_a_row_to_its_partition() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table p (k int primary key, v text) partition by list (k)",
            "",
        ),
        ("create table p1 partition of p for values in (1)", ""),
        ("create table p2 partition of p for values in (2, 3)", ""),
        ("insert into p values (1, 'a'), (2, 'b')", ""),
        (
            "merge into p using (values (1)) s(k) on p.k = s.k when matched then update set k = 3",
            "",
        ),
        (
            "select tableoid::regclass, * from p order by k",
            "p2|2|b\np2|3|a",
        ),
        (
            "select tableoid::regclass, * from p order by k",
            "p2|2|b\np2|3|a",
        ),
        (
            "merge into p using (values (1)) s(k) on p.k = s.k when matched then update set k = 2",
            "",
        ),
        (
            "select tableoid::regclass, * from p order by k",
            "p2|2|b\np2|3|a",
        ),
        (
            "merge into p using (values (1, 'x'), (5, 'y')) s(k, v) on p.k = s.k when matched then update set v = s.v when not matched then insert values (s.k, s.v)",
            "ERROR:  23514: no partition of relation \"p\" found for row\nDETAIL:  Partition key of the failing row contains (k) = (5).",
        ),
        (
            "select tableoid::regclass, * from p order by k",
            "p2|2|b\np2|3|a",
        ),
        (
            "merge into p using (values (1, 'x'), (2, 'y')) s(k, v) on p.k = s.k when matched and s.k = 1 then delete when matched then update set v = p.v || s.v when not matched by source then update set v = 'gone'",
            "",
        ),
        (
            "select tableoid::regclass, * from p order by k",
            "p2|2|by\np2|3|gone",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn merge_reads_the_target_as_of_its_start() {
    let mut e = Engine::new();
    let cases = [
        ("create table p (k int, v text) partition by list (k)", ""),
        ("create table p1 partition of p for values in (1)", ""),
        (
            "create table p2 partition of p for values in (2, 3) partition by list (k)",
            "",
        ),
        ("create table p2a partition of p2 for values in (2)", ""),
        ("create table p2b partition of p2 for values in (3)", ""),
        ("insert into p values (1, 'a'), (2, 'b'), (3, 'c')", ""),
        (
            "merge into p using (values ('a'), ('zz')) s(v) on p.v = s.v when matched then update set v = 'zz' when not matched then insert values (1, s.v) returning merge_action(), p.*",
            "UPDATE|1|zz\nINSERT|1|zz",
        ),
        (
            "merge into p using (values (2), (3)) s(k) on p.k = s.k when matched then update set v = p.v || '!' returning tableoid::regclass, p.*",
            "p2a|2|b!\np2b|3|c!",
        ),
        (
            "merge into p using (values (1)) s(k) on p.k = s.k when matched then update set k = 2",
            "",
        ),
        (
            "merge into p using (values (2)) s(k) on p.k = s.k when matched then update set v = v || '?'",
            "",
        ),
        (
            "select tableoid::regclass, * from p order by k, v",
            "p2a|2|b!?\np2a|2|zz?\np2a|2|zz?\np2b|3|c!",
        ),
        ("insert into p values (1, 'm')", ""),
        (
            "merge into p using (values (1), (2)) s(k) on p.k = s.k when matched then update set v = v || '+', k = case when p.k = 1 then 2 else p.k end",
            "",
        ),
        (
            "select tableoid::regclass, * from p order by k, v",
            "p2a|2|b!?+\np2a|2|m+\np2a|2|zz?+\np2a|2|zz?+\np2b|3|c!",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
