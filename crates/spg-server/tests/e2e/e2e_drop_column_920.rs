//! 9.2.0 — `DROP COLUMN` leaves every constraint on the column it named.
//!
//! Constraints hold columns by position, and a drop moved every later
//! column down. A foreign key of another table that read the dropped
//! table went on reading the old position: a valid key was refused and a
//! missing one accepted. An exclusion constraint and a partitioned
//! table's key did the same, so conflicting ranges went in and every
//! insert into the partitioned table found no partition. A column other
//! tables' keys, partitions or children rest on was dropped without
//! PostgreSQL's refusals, and a parent's drop did not reach its children
//! the way PostgreSQL's does. Expected values are PostgreSQL 18.6's for
//! the same statements; each state is read again after the server is
//! killed, and after a checkpoint and another kill.

#[path = "e2e_constant_builtin_calls_920/mod.rs"]
mod e2e_constant_builtin_calls_920;

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::net::TcpStream;
use std::path::Path;
use std::process::Child;

pub(crate) fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

pub(crate) fn err(s: &mut TcpStream, sql: &str) -> String {
    q(s, sql).expect_err(sql)
}

/// Run `check` live, after a kill, and after a checkpoint and a kill.
pub(crate) fn across_restarts(
    dir: &Path,
    mut child: Child,
    check: impl Fn(&mut TcpStream),
) -> Child {
    let mut s = reconnect(dir);
    check(&mut s);
    for checkpoint in [false, true] {
        if checkpoint {
            ok(&mut s, "CHECKPOINT");
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let next;
        (next, s) = start(dir);
        child = next;
        check(&mut s);
    }
    child
}

/// A server on `dir`, and a session on it; the address is kept beside
/// the data for `reconnect`.
pub(crate) fn start(dir: &Path) -> (Child, TcpStream) {
    let (child, addr) = spawn(dir);
    std::fs::write(dir.join("addr"), &addr).unwrap();
    (child, connect(&addr))
}

pub(crate) fn reconnect(dir: &Path) -> TcpStream {
    connect(&std::fs::read_to_string(dir.join("addr")).unwrap())
}

#[test]
fn a_key_reads_its_column_after_an_earlier_one_is_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE p (a int, b int PRIMARY KEY, c int)",
        "INSERT INTO p VALUES (1, 10, 100), (2, 20, 200)",
        "CREATE TABLE ch (x int REFERENCES p (b))",
        "INSERT INTO ch VALUES (10)",
        "ALTER TABLE p DROP COLUMN a",
        "INSERT INTO ch VALUES (20)",
        "CREATE TABLE sr (a int, id int PRIMARY KEY, parent int REFERENCES sr (id))",
        "INSERT INTO sr VALUES (0, 1, NULL), (0, 2, 1)",
        "ALTER TABLE sr DROP COLUMN a",
        "INSERT INTO sr VALUES (3, 2)",
        "CREATE TABLE ex (a int, r int4range, EXCLUDE USING gist (r WITH &&))",
        "INSERT INTO ex VALUES (1, '[1,5)')",
        "ALTER TABLE ex DROP COLUMN a",
        "INSERT INTO ex VALUES ('[10,12)')",
        // a constraint on the dropped column goes with it
        "CREATE TABLE ex2 (r int4range, b int, EXCLUDE USING gist (r WITH &&))",
        "INSERT INTO ex2 VALUES ('[1,5)', 1)",
        "ALTER TABLE ex2 DROP COLUMN r",
        "INSERT INTO ex2 VALUES (1)",
        "INSERT INTO ex2 VALUES (1)",
        "CREATE TABLE pt (a int, k int, v text) PARTITION BY RANGE (k)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt VALUES (1, 5, 'x')",
        "ALTER TABLE pt DROP COLUMN a",
        "INSERT INTO pt VALUES (15, 'y')",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert!(err(s, "INSERT INTO ch VALUES (100)").contains("\"ch_x_fkey\""));
        assert!(err(s, "DELETE FROM p WHERE b = 10").contains("\"ch_x_fkey\""));
        assert!(err(s, "INSERT INTO sr VALUES (4, 99)").contains("\"sr_parent_fkey\""));
        assert!(err(s, "INSERT INTO ex VALUES ('[3,8)')").contains("\"ex_r_excl\""));
        ok(s, "BEGIN");
        ok(s, "INSERT INTO ch VALUES (20)");
        ok(s, "INSERT INTO pt VALUES (6, 'z')");
        ok(s, "ROLLBACK");
        assert_eq!(
            one(
                s,
                "SELECT concat_ws('|', (SELECT string_agg(x::text, ',' ORDER BY x) FROM ch), \
                 (SELECT count(*) FROM ex), \
                 (SELECT count(*) FROM pg_constraint WHERE conrelid = 'ex2'::regclass), \
                 (SELECT string_agg(tableoid::regclass::text || ':' || k, ',' ORDER BY k) FROM pt))"
            ),
            "10,20|2|0|pt1:5,pt2:15"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_column_something_rests_on_is_refused_as_postgresql_refuses_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE p (a int, b int PRIMARY KEY, c int)",
        "CREATE TABLE ch (x int REFERENCES p (b))",
        "CREATE TABLE pt (a int, k int, v text) PARTITION BY RANGE (k)",
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE ip (a int, b int)",
        "CREATE TABLE ic () INHERITS (ip)",
        "CREATE TABLE ap (a int, b int)",
        "CREATE TABLE ac () INHERITS (ap)",
        "CREATE TABLE ac0 () INHERITS (ap)",
        "ALTER TABLE ac ADD PRIMARY KEY (a)",
        "CREATE TABLE r (x int REFERENCES ac (a))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER TABLE p DROP COLUMN b"),
        "2BP01 cannot drop column b of table p because other objects depend on it"
    );
    assert_eq!(
        err(&mut s, "ALTER TABLE pt DROP COLUMN k"),
        "42P16 cannot drop column \"k\" because it is part of the partition key of relation \"pt\""
    );
    assert_eq!(
        err(&mut s, "ALTER TABLE pt1 DROP COLUMN a"),
        "42P16 cannot drop inherited column \"a\""
    );
    assert_eq!(
        err(&mut s, "ALTER TABLE ic DROP COLUMN a"),
        "42P16 cannot drop inherited column \"a\""
    );
    assert_eq!(
        err(&mut s, "ALTER TABLE ONLY pt DROP COLUMN a"),
        "42P16 cannot drop column from only the partitioned table when partitions exist"
    );
    // a child's column a key rests on stops the parent's drop, whole
    assert_eq!(
        err(&mut s, "ALTER TABLE ap DROP COLUMN a"),
        "2BP01 cannot drop desired object(s) because other objects depend on them"
    );
    let cols = "SELECT string_agg(attrelid::regclass::text || ':' || attname, ',' ORDER BY attrelid::regclass::text, attnum) \
                FROM pg_attribute WHERE attrelid IN ('ap'::regclass, 'ac'::regclass, 'ac0'::regclass) \
                AND attnum > 0 AND NOT attisdropped";
    assert_eq!(one(&mut s, cols), "ac:a,ac:b,ac0:a,ac0:b,ap:a,ap:b");
    // CASCADE takes the keys with the column
    ok(&mut s, "ALTER TABLE p DROP COLUMN b CASCADE");
    ok(&mut s, "ALTER TABLE ap DROP COLUMN a CASCADE");
    ok(&mut s, "ALTER TABLE pt DROP COLUMN v");
    let mut child = across_restarts(&dir, child, move |s| {
        assert_eq!(
            one(
                s,
                "SELECT count(*) FROM pg_constraint WHERE conrelid IN ('ch'::regclass, 'r'::regclass) AND contype = 'f'"
            ),
            "0"
        );
        assert_eq!(one(s, cols), "ac:b,ac0:b,ap:b");
        assert_eq!(
            one(
                s,
                "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
                 WHERE attrelid = 'pt1'::regclass AND attnum > 0 AND NOT attisdropped"
            ),
            "a,k"
        );
        ok(s, "BEGIN");
        ok(s, "INSERT INTO ch VALUES (12345)");
        ok(s, "ROLLBACK");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_parent_drop_takes_only_what_a_child_has_from_it_alone() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ip (a int, b int)",
        "CREATE TABLE ic (c int) INHERITS (ip)",
        "CREATE TABLE m1 (x int, y int)",
        "CREATE TABLE m2 (x int, z int)",
        "CREATE TABLE mc () INHERITS (m1, m2)",
        "CREATE TABLE lp (a int, b int)",
        "CREATE TABLE lc (a int, d int) INHERITS (lp)",
        "CREATE TABLE np (a int, b int)",
        "CREATE TABLE nc (c int) INHERITS (np)",
        "CREATE TABLE ap (a int, b int)",
        "CREATE TABLE ac (a int, b int, c int)",
        "ALTER TABLE ac INHERIT ap",
        "CREATE TABLE gp (a int, b int)",
        "CREATE TABLE gc () INHERITS (gp)",
        "CREATE TABLE gg () INHERITS (gc)",
        "CREATE TABLE q (a int, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE q2 (a int, k int)",
        "ALTER TABLE q ATTACH PARTITION q2 FOR VALUES FROM (0) TO (10)",
        "CREATE VIEW att AS SELECT attrelid::regclass::text AS t, \
         string_agg(attname || ':' || attislocal || ':' || attinhcount, ',' ORDER BY attnum) AS cols \
         FROM pg_attribute WHERE attrelid IN ('ic'::regclass, 'mc'::regclass, 'lc'::regclass, \
         'nc'::regclass, 'ac'::regclass, 'gg'::regclass, 'q2'::regclass) \
         AND attnum > 0 AND NOT attisdropped GROUP BY attrelid",
    ] {
        ok(&mut s, sql);
    }
    let all = "SELECT string_agg(t || '=' || cols, ' ' ORDER BY t) FROM att";
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, all),
            "ac=a:true:1,b:true:1,c:true:0 gg=a:false:1,b:false:1 ic=a:false:1,b:false:1,c:true:0 \
             lc=a:true:1,b:false:1,d:true:0 mc=x:false:2,y:false:1,z:false:1 \
             nc=a:false:1,b:false:1,c:true:0 q2=a:false:1,k:false:1"
        );
    });
    let mut s = reconnect(&dir);
    for sql in [
        "ALTER TABLE ip DROP COLUMN a",
        "ALTER TABLE m1 DROP COLUMN x",
        "ALTER TABLE lp DROP COLUMN a",
        "ALTER TABLE ONLY np DROP COLUMN a",
        "ALTER TABLE ap DROP COLUMN a",
        "ALTER TABLE gp DROP COLUMN a",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, all),
            "ac=a:true:0,b:true:1,c:true:0 gg=b:false:1 ic=b:false:1,c:true:0 \
             lc=a:true:0,b:false:1,d:true:0 mc=x:false:1,y:false:1,z:false:1 \
             nc=a:true:0,b:false:1,c:true:0 q2=a:false:1,k:false:1"
        );
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "ALTER TABLE m2 DROP COLUMN x");
    ok(&mut s, "ALTER TABLE nc DROP COLUMN a");
    assert_eq!(
        one(&mut s, all),
        "ac=a:true:0,b:true:1,c:true:0 gg=b:false:1 ic=b:false:1,c:true:0 \
         lc=a:true:0,b:false:1,d:true:0 mc=y:false:1,z:false:1 \
         nc=b:false:1,c:true:0 q2=a:false:1,k:false:1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn inherited_columns_of_two_types_are_refused() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t1 (a int)");
    ok(&mut s, "CREATE TABLE t2 (a text)");
    assert_eq!(
        err(&mut s, "CREATE TABLE tc () INHERITS (t1, t2)"),
        "42804 inherited column \"a\" has a type conflict"
    );
    assert_eq!(
        err(&mut s, "CREATE TABLE td (a text) INHERITS (t1)"),
        "42804 column \"a\" has a type conflict"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn only_and_attach_settle_what_a_child_declares() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE o1 (x int)",
        "CREATE TABLE o2 (x int)",
        "CREATE TABLE oc () INHERITS (o1, o2)",
        "ALTER TABLE ONLY o1 DROP COLUMN x",
        "CREATE TABLE q (a int, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE yp (a int)",
        "CREATE TABLE y (a int, k int)",
        "ALTER TABLE y INHERIT yp",
        "ALTER TABLE y NO INHERIT yp",
        "ALTER TABLE q ATTACH PARTITION y FOR VALUES FROM (10) TO (20)",
    ] {
        ok(&mut s, sql);
    }
    let cols = |t: &str| {
        format!(
            "SELECT string_agg(attname || ':' || attislocal || ':' || attinhcount, ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = '{t}'::regclass AND attnum > 0 AND NOT attisdropped"
        )
    };
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, &cols("oc")), "x:true:1");
        assert_eq!(one(s, &cols("y")), "a:false:1,k:false:1");
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "ALTER TABLE o2 DROP COLUMN x");
    assert_eq!(one(&mut s, &cols("oc")), "x:true:0");
    child.kill().unwrap();
    child.wait().unwrap();
}
