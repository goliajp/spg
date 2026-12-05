//! 9.2.0 — a table's rules fire as PostgreSQL 18.6 fires them: every rule
//! command, ALSO or INSTEAD, in rule name order over the rows the statement
//! as written matches, then (for UPDATE and DELETE) the statement itself
//! unless an unconditional INSTEAD rule replaced it.
//!
//! A DO ALSO rule beside a DO INSTEAD NOTHING rule ran over no rows at all,
//! and beside a conditional one only over the rows the statement kept; an
//! unconditional INSTEAD command dropped the ALSO rules; rules fired in
//! creation order; an ALSO command of an UPDATE or DELETE ran after the
//! statement and saw its effect. Expected values are PostgreSQL 18.6's for
//! the same statements.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

const SETUP: [&str; 3] = [
    "create table t (id int, v int)",
    "create table a (seq serial, id int, k text, v int)",
    "insert into t values (1, 10), (2, 20), (3, 30)",
];

fn audit(s: &mut std::net::TcpStream) -> Vec<String> {
    ok(s, "select id, k, v from a order by seq")
}

fn reset(s: &mut std::net::TcpStream) {
    ok(s, "drop table t cascade");
    ok(s, "drop table a");
    for sql in SETUP {
        ok(s, sql);
    }
}

#[test]
fn also_rules_fire_beside_instead_rules() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    // DELETE: the ALSO command runs, nothing is deleted
    for sql in [
        "create rule r3 as on delete to t do also insert into a (id, k, v) values (old.id, 'D', old.v)",
        "create rule r4 as on delete to t do instead nothing",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "delete from t where id = 3");
    assert_eq!(ok(&mut s, "select count(*) from t"), ["3"]);
    assert_eq!(audit(&mut s), ["3|D|30"]);

    // UPDATE: the same
    reset(&mut s);
    for sql in [
        "create rule u1 as on update to t do also insert into a (id, k, v) values (old.id, 'U', new.v)",
        "create rule u2 as on update to t do instead nothing",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "update t set v = v + 1 where id <= 2");
    assert_eq!(
        ok(&mut s, "select id, v from t order by id"),
        ["1|10", "2|20", "3|30"]
    );
    assert_eq!(audit(&mut s), ["1|U|11", "2|U|21"]);

    // INSERT: the same, VALUES and SELECT alike
    reset(&mut s);
    ok(&mut s, "delete from t");
    for sql in [
        "create rule i1 as on insert to t do also insert into a (id, k, v) values (new.id, 'I', new.v)",
        "create rule i2 as on insert to t do instead nothing",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "insert into t values (1, 10), (2, 20)");
    ok(&mut s, "insert into t select 3, 30");
    assert_eq!(ok(&mut s, "select count(*) from t"), ["0"]);
    assert_eq!(audit(&mut s), ["1|I|10", "2|I|20", "3|I|30"]);

    // a conditional INSTEAD NOTHING keeps its rows from the DELETE, not from
    // the ALSO command
    reset(&mut s);
    for sql in [
        "create rule c1 as on delete to t do also insert into a (id, k, v) values (old.id, 'D', old.v)",
        "create rule c2 as on delete to t where old.v > 15 do instead nothing",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "delete from t");
    assert_eq!(
        ok(&mut s, "select id, v from t order by id"),
        ["2|20", "3|30"]
    );
    assert_eq!(audit(&mut s), ["1|D|10", "2|D|20", "3|D|30"]);

    // the conditional UPDATE form
    reset(&mut s);
    for sql in [
        "create rule h1 as on update to t do also insert into a (id, k, v) values (old.id, 'U', new.v)",
        "create rule h2 as on update to t where old.v > 15 do instead nothing",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "update t set v = v + 1");
    assert_eq!(
        ok(&mut s, "select id, v from t order by id"),
        ["1|11", "2|20", "3|30"]
    );
    assert_eq!(audit(&mut s), ["1|U|11", "2|U|21", "3|U|31"]);

    // a conditional ALSO rule beside an INSTEAD NOTHING
    reset(&mut s);
    for sql in [
        "create rule d1 as on delete to t where old.v > 15 do also insert into a (id, k, v) values (old.id, 'D', old.v)",
        "create rule d2 as on delete to t do instead nothing",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "delete from t");
    assert_eq!(ok(&mut s, "select count(*) from t"), ["3"]);
    assert_eq!(audit(&mut s), ["2|D|20", "3|D|30"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn rules_fire_in_name_order_before_the_statement() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    ok(&mut s, "delete from t where id = 3");
    // created C, B, A: they fire A, B, C, and the INSTEAD command keeps the rows
    for sql in [
        "create rule rc as on delete to t do also insert into a (id, k, v) values (old.id, 'C', old.v)",
        "create rule rb as on delete to t do instead insert into a (id, k, v) values (old.id, 'B', old.v)",
        "create rule ra as on delete to t do also insert into a (id, k, v) values (old.id, 'A', old.v)",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "delete from t");
    assert_eq!(ok(&mut s, "select count(*) from t"), ["2"]);
    assert_eq!(
        audit(&mut s),
        ["1|A|10", "2|A|20", "1|B|10", "2|B|20", "1|C|10", "2|C|20"]
    );

    // an ALSO command of a DELETE or UPDATE sees the table before the statement
    reset(&mut s);
    ok(
        &mut s,
        "create rule e1 as on delete to t do also \
         insert into a (id, k, v) select old.id, 'cnt', (select count(*) from t)",
    );
    ok(&mut s, "delete from t where id = 2");
    assert_eq!(ok(&mut s, "select count(*) from t"), ["2"]);
    assert_eq!(audit(&mut s), ["2|cnt|3"]);
    reset(&mut s);
    ok(
        &mut s,
        "create rule j1 as on update to t do also \
         insert into a (id, k, v) select old.id, 'sum', (select sum(v) from t)",
    );
    ok(&mut s, "update t set v = v + 100 where id = 1");
    assert_eq!(audit(&mut s), ["1|sum|60"]);
    // ... and of an INSERT, the table after it
    reset(&mut s);
    ok(
        &mut s,
        "create rule f1 as on insert to t do also \
         insert into a (id, k, v) select new.id, 'cnt', (select count(*) from t)",
    );
    ok(&mut s, "insert into t values (4, 40)");
    assert_eq!(audit(&mut s), ["4|cnt|4"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
