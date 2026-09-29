//! 9.2.0 — `ALTER TABLE` on a parent reaches its children.
//!
//! Only the parent was changed: a column added to a partitioned table
//! left every insert into it short of a column, a column added to an
//! inheritance parent was missing from its children, and a rename, a new
//! type, a default, a NOT NULL or a CHECK stayed on the parent. A child
//! could change on its own what it had from a parent, `ONLY` was ignored,
//! and `CHECK … NO INHERIT` did not parse. Expected values are PostgreSQL
//! 18.6's for the same statements; states are read again after a kill,
//! and after a checkpoint and a kill.

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const CONS: &str = "CREATE VIEW cons AS SELECT conrelid::regclass::text || ':' || conname || ':' \
    || contype::text || ':' || conislocal || ':' || coninhcount || ':' || connoinherit AS c \
    FROM pg_constraint WHERE contype IN ('c', 'n')";

fn cons(s: &mut std::net::TcpStream, tables: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(c, ' ' ORDER BY c COLLATE \"C\") FROM cons \
             WHERE split_part(c, ':', 1) IN ({tables})"
        ),
    )
}

#[test]
fn a_column_added_to_a_parent_reaches_every_child() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE p (a int, b int)",
        "CREATE TABLE c () INHERITS (p)",
        "CREATE TABLE c2 (z int) INHERITS (p)",
        "CREATE TABLE q (a int, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE q1 PARTITION OF q FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE q2 PARTITION OF q FOR VALUES FROM (10) TO (20)",
    ] {
        ok(&mut s, sql);
    }
    for t in ["p", "q"] {
        assert_eq!(
            err(&mut s, &format!("ALTER TABLE ONLY {t} ADD COLUMN w int")),
            "42P16 column must be added to child tables too"
        );
    }
    for sql in [
        "ALTER TABLE p ADD COLUMN z int",
        "ALTER TABLE p ADD COLUMN y text DEFAULT 'd' NOT NULL",
        "ALTER TABLE p ADD COLUMN x int CHECK (x > 0)",
        "ALTER TABLE q ADD COLUMN v text DEFAULT 'x'",
        "INSERT INTO c (a) VALUES (1)",
        "INSERT INTO q VALUES (1, 5, 'a'), (2, 12, 'b')",
        "CREATE VIEW att AS SELECT attrelid::regclass::text AS t, string_agg(attname || ':' \
         || format_type(atttypid, atttypmod) || ':' || attnotnull || ':' || attislocal || ':' \
         || attinhcount, ',' ORDER BY attnum) AS cols FROM pg_attribute \
         WHERE attrelid IN ('p'::regclass, 'c'::regclass, 'c2'::regclass, 'q1'::regclass) \
         AND attnum > 0 AND NOT attisdropped GROUP BY attrelid",
        CONS,
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT string_agg(t || '=' || cols, ' ' ORDER BY t) FROM att"
            ),
            "c=a:integer:false:false:1,b:integer:false:false:1,z:integer:false:false:1,\
             y:text:true:false:1,x:integer:false:false:1 \
             c2=a:integer:false:false:1,b:integer:false:false:1,z:integer:false:true:1,\
             y:text:true:false:1,x:integer:false:false:1 \
             p=a:integer:false:true:0,b:integer:false:true:0,z:integer:false:true:0,\
             y:text:true:true:0,x:integer:false:true:0 \
             q1=a:integer:false:false:1,k:integer:false:false:1,v:text:false:false:1"
        );
        assert_eq!(
            cons(s, "'p', 'c', 'c2'"),
            "c2:p_x_check:c:false:1:false c2:p_y_not_null:n:false:1:false \
             c:p_x_check:c:false:1:false c:p_y_not_null:n:false:1:false \
             p:p_x_check:c:true:0:false p:p_y_not_null:n:true:0:false"
        );
        assert_eq!(one(s, "SELECT a || '|' || y FROM c"), "1|d");
        assert!(err(s, "INSERT INTO c (a, x) VALUES (2, -1)").contains("\"p_x_check\""));
        assert_eq!(
            one(
                s,
                "SELECT string_agg(tableoid::regclass::text || ':' || a || ':' || v, ' ' ORDER BY a) FROM q"
            ),
            "q1:1:a q2:2:b"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_child_cannot_change_alone_what_it_has_from_a_parent() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE p (a int NOT NULL, b int, CONSTRAINT bpos CHECK (b > 0))",
        "CREATE TABLE c () INHERITS (p)",
        "CREATE TABLE q (a int, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE q1 PARTITION OF q FOR VALUES FROM (0) TO (10)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "ALTER TABLE c RENAME COLUMN a TO aa",
            "42P16 cannot rename inherited column \"a\"",
        ),
        (
            "ALTER TABLE q1 RENAME COLUMN a TO aa",
            "42P16 cannot rename inherited column \"a\"",
        ),
        (
            "ALTER TABLE ONLY p RENAME COLUMN a TO aa",
            "42P16 inherited column \"a\" must be renamed in child tables too",
        ),
        (
            "ALTER TABLE c ALTER COLUMN b TYPE bigint",
            "42P16 cannot alter inherited column \"b\"",
        ),
        (
            "ALTER TABLE ONLY p ALTER COLUMN b TYPE bigint",
            "42P16 type of inherited column \"b\" must be changed in child tables too",
        ),
        (
            "ALTER TABLE c ALTER COLUMN a DROP NOT NULL",
            "42P16 cannot drop inherited constraint \"p_a_not_null\" of relation \"c\"",
        ),
        (
            "ALTER TABLE ONLY q ALTER COLUMN a SET NOT NULL",
            "42P16 constraint must be added to child tables too",
        ),
        (
            "ALTER TABLE ONLY p ADD CONSTRAINT bpos2 CHECK (b > 0)",
            "42P16 constraint must be added to child tables too",
        ),
        (
            "ALTER TABLE c DROP CONSTRAINT bpos",
            "42P16 cannot drop inherited constraint \"bpos\" of relation \"c\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // NO INHERIT stays on the parent, which ONLY may then add
    ok(
        &mut s,
        "ALTER TABLE ONLY p ADD CONSTRAINT bpos3 CHECK (b > 0) NO INHERIT",
    );
    ok(&mut s, CONS);
    assert_eq!(
        cons(&mut s, "'p', 'c'"),
        "c:bpos:c:false:1:false c:p_a_not_null:n:false:1:false \
         p:bpos3:c:true:0:true p:bpos:c:true:0:false p:p_a_not_null:n:true:0:false"
    );
    // table-level NO INHERIT, and a second unnamed CHECK named past the first
    for sql in [
        "CREATE TABLE tn (a int, CHECK (a > 0) NO INHERIT)",
        "CREATE TABLE tnc () INHERITS (tn)",
        "ALTER TABLE tn ADD CHECK (a < 100) NO INHERIT",
        "INSERT INTO tnc VALUES (-1), (500)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        cons(&mut s, "'tn', 'tnc'"),
        "tn:tn_a_check1:c:true:0:true tn:tn_a_check:c:true:0:true"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn rename_type_default_and_not_null_reach_the_children() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE np (a int NOT NULL, b int NOT NULL)",
        "CREATE TABLE nc (a int NOT NULL) INHERITS (np)",
        "CREATE TABLE nc2 () INHERITS (np)",
        "CREATE TABLE nc3 () INHERITS (nc2)",
        "CREATE TABLE g (a int)",
        "CREATE TABLE gc () INHERITS (g)",
        "CREATE TABLE gcc () INHERITS (gc)",
        "ALTER TABLE g ADD COLUMN z int CHECK (z > 0) DEFAULT 5",
        "ALTER TABLE g RENAME COLUMN z TO zz",
        "ALTER TABLE g ALTER COLUMN zz TYPE bigint",
        "ALTER TABLE g ALTER COLUMN zz SET DEFAULT 6",
        "INSERT INTO gcc (a) VALUES (1)",
        "CREATE TABLE dq (a int NOT NULL, k int) PARTITION BY RANGE (k)",
        "CREATE TABLE dq1 PARTITION OF dq FOR VALUES FROM (0) TO (10)",
        "ALTER TABLE dq ALTER COLUMN k SET NOT NULL",
        "ALTER TABLE dq DETACH PARTITION dq1",
        CONS,
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        cons(&mut s, "'np', 'nc', 'nc2', 'nc3'"),
        "nc2:np_a_not_null:n:false:1:false nc2:np_b_not_null:n:false:1:false \
         nc3:np_a_not_null:n:false:1:false nc3:np_b_not_null:n:false:1:false \
         nc:nc_a_not_null:n:true:1:false nc:np_b_not_null:n:false:1:false \
         np:np_a_not_null:n:true:0:false np:np_b_not_null:n:true:0:false"
    );
    ok(&mut s, "ALTER TABLE np ALTER COLUMN a DROP NOT NULL");
    ok(&mut s, "ALTER TABLE ONLY np ALTER COLUMN b DROP NOT NULL");
    let mut child = across_restarts(&dir, child, |s| {
        // the children keep what ONLY left them, under the name it had
        assert_eq!(
            cons(s, "'np', 'nc', 'nc2', 'nc3'"),
            "nc2:np_b_not_null:n:true:0:false nc3:np_b_not_null:n:false:1:false \
             nc:nc_a_not_null:n:true:0:false nc:np_b_not_null:n:true:0:false"
        );
        assert_eq!(
            one(
                s,
                "SELECT string_agg(attrelid::regclass::text || ':' || format_type(atttypid, atttypmod), ' ' \
                 ORDER BY attrelid::regclass::text) FROM pg_attribute WHERE attname = 'zz'"
            ),
            "g:bigint gc:bigint gcc:bigint"
        );
        // a detached partition keeps its NOT NULL under the parent's name
        assert_eq!(
            cons(s, "'dq', 'dq1'"),
            "dq1:dq_a_not_null:n:true:0:false dq1:dq_k_not_null:n:true:0:false \
             dq:dq_a_not_null:n:true:0:false dq:dq_k_not_null:n:true:0:false"
        );
        assert_eq!(one(s, "SELECT a || '|' || zz FROM gcc"), "1|6");
        assert!(err(s, "INSERT INTO gcc (a, zz) VALUES (1, -1)").contains("\"g_z_check\""));
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn check_constraints_pass_down_and_merge() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE r (a int, CONSTRAINT ck CHECK (a > 0), b int CHECK (b > 0) NO INHERIT)",
        "CREATE TABLE rc (a int, CONSTRAINT ck CHECK (a > 0)) INHERITS (r)",
        "CREATE TABLE re () INHERITS (r)",
        "CREATE TABLE m1 (a int, CONSTRAINT mk CHECK (a > 0))",
        "CREATE TABLE m2 (a int, CONSTRAINT mk CHECK (a > 0))",
        "CREATE TABLE mc () INHERITS (m1, m2)",
        "CREATE TABLE g (a int)",
        "CREATE TABLE gc () INHERITS (g)",
        "CREATE TABLE gcc () INHERITS (gc)",
        "ALTER TABLE g ADD CONSTRAINT apos CHECK (a > 0) NOT VALID",
        "ALTER TABLE m1 DROP CONSTRAINT mk",
        // a child's own CHECK of the same name and predicate is merged
        "CREATE TABLE s (a int)",
        "CREATE TABLE sc (a int, CONSTRAINT sk CHECK (a > 0))",
        "CREATE TABLE sd (a int, CONSTRAINT sk CHECK (a > 1))",
        "ALTER TABLE sc INHERIT s",
        "ALTER TABLE sd INHERIT s",
        CONS,
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER TABLE s ADD CONSTRAINT sk CHECK (a > 0)"),
        "42710 constraint \"sk\" for relation \"sd\" already exists"
    );
    ok(&mut s, "ALTER TABLE sd NO INHERIT s");
    ok(&mut s, "ALTER TABLE s ADD CONSTRAINT sk CHECK (a > 0)");
    assert_eq!(
        err(
            &mut s,
            "CREATE TABLE rd (a int, CONSTRAINT ck CHECK (a > 1)) INHERITS (r)"
        ),
        "42710 constraint \"ck\" for relation \"rd\" already exists"
    );
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            cons(
                s,
                "'r', 'rc', 're', 'm2', 'mc', 'g', 'gc', 'gcc', 's', 'sc'"
            ),
            "g:apos:c:true:0:false gc:apos:c:false:1:false gcc:apos:c:false:1:false \
             m2:mk:c:true:0:false mc:mk:c:false:1:false \
             r:ck:c:true:0:false r:r_b_check:c:true:0:true \
             rc:ck:c:true:1:false re:ck:c:false:1:false \
             s:sk:c:true:0:false sc:sk:c:true:1:false"
        );
        assert!(err(s, "INSERT INTO gcc VALUES (-1)").contains("\"apos\""));
        ok(s, "BEGIN");
        ok(s, "INSERT INTO re VALUES (1, -1)");
        ok(s, "ROLLBACK");
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "ALTER TABLE r DROP CONSTRAINT ck");
    ok(&mut s, "ALTER TABLE g DROP CONSTRAINT apos");
    ok(&mut s, "ALTER TABLE m2 DROP CONSTRAINT mk");
    assert_eq!(
        cons(&mut s, "'r', 'rc', 're', 'mc', 'g', 'gc', 'gcc'"),
        "r:r_b_check:c:true:0:true rc:ck:c:true:0:false"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn inherit_takes_only_a_child_that_has_what_the_parent_passes_down() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE m (a int, b text)",
        "CREATE TABLE mc (a int)",
        "CREATE TABLE mc2 (a int, b int)",
        "CREATE TABLE np (a int NOT NULL)",
        "CREATE TABLE nc1 (a int)",
        "CREATE TABLE nc2 (a int NOT NULL)",
        "CREATE TABLE cp (a int CHECK (a > 0))",
        "CREATE TABLE cc3 (a int)",
        "CREATE TABLE cc4 (a int, CONSTRAINT cp_a_check CHECK (a > 1))",
        "CREATE TABLE cc5 (a int, CONSTRAINT cp_a_check CHECK (a > 0))",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "ALTER TABLE mc INHERIT m",
            "42804 child table is missing column \"b\"",
        ),
        (
            "ALTER TABLE mc2 INHERIT m",
            "42804 child table \"mc2\" has different type for column \"b\"",
        ),
        (
            "ALTER TABLE nc1 INHERIT np",
            "42804 column \"a\" in child table \"nc1\" must be marked NOT NULL",
        ),
        (
            "ALTER TABLE cc3 INHERIT cp",
            "42804 child table is missing constraint \"cp_a_check\"",
        ),
        (
            "ALTER TABLE cc4 INHERIT cp",
            "42804 child table \"cc4\" has different definition for check constraint \"cp_a_check\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "ALTER TABLE nc2 INHERIT np");
    ok(&mut s, "ALTER TABLE cc5 INHERIT cp");
    ok(&mut s, CONS);
    assert_eq!(
        cons(&mut s, "'nc2', 'cc5'"),
        "cc5:cp_a_check:c:true:1:false nc2:nc2_a_not_null:n:true:1:false"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn only_leaves_a_child_what_no_other_parent_passes_down() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        CONS,
        "CREATE TABLE p1 (b int NOT NULL, CONSTRAINT mk CHECK (b > 0))",
        "CREATE TABLE p2 (b int NOT NULL, CONSTRAINT mk CHECK (b > 0))",
        "CREATE TABLE pm () INHERITS (p1, p2)",
        "ALTER TABLE ONLY p1 ALTER COLUMN b DROP NOT NULL",
        "ALTER TABLE ONLY p1 DROP CONSTRAINT mk",
        // one parent: the child keeps it as its own, through the parent
        // taking it again and dropping it again
        "CREATE TABLE sp (a int NOT NULL)",
        "CREATE TABLE sc () INHERITS (sp)",
        "ALTER TABLE ONLY sp ALTER COLUMN a DROP NOT NULL",
        "ALTER TABLE sp ALTER COLUMN a SET NOT NULL",
        "ALTER TABLE sp ALTER COLUMN a DROP NOT NULL",
        // a NOT NULL the child was given after it was made keeps its name
        "CREATE TABLE ap (a int)",
        "CREATE TABLE ac () INHERITS (ap)",
        "ALTER TABLE ap ADD COLUMN c int NOT NULL DEFAULT 0",
        "ALTER TABLE ONLY ap ALTER COLUMN c DROP NOT NULL",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            cons(s, "'p1', 'p2', 'pm', 'sp', 'sc', 'ap', 'ac'"),
            "ac:ap_c_not_null:n:true:0:false p2:mk:c:true:0:false \
             p2:p2_b_not_null:n:true:0:false pm:mk:c:false:1:false \
             pm:p1_b_not_null:n:false:1:false sc:sp_a_not_null:n:true:0:false"
        );
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "ALTER TABLE p2 ALTER COLUMN b DROP NOT NULL");
    ok(&mut s, "ALTER TABLE p2 DROP CONSTRAINT mk");
    assert_eq!(cons(&mut s, "'p1', 'p2', 'pm'"), "NULL");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_not_null_keeps_its_name_until_it_is_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let name =
        "SELECT conname FROM pg_constraint WHERE conrelid = 'rn'::regclass AND contype = 'n'";
    ok(&mut s, "CREATE TABLE rn (a int NOT NULL)");
    ok(&mut s, "ALTER TABLE rn RENAME COLUMN a TO aa");
    assert_eq!(one(&mut s, name), "rn_a_not_null");
    ok(&mut s, "ALTER TABLE rn ALTER COLUMN aa DROP NOT NULL");
    ok(&mut s, "ALTER TABLE rn ALTER COLUMN aa SET NOT NULL");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, name), "rn_aa_not_null");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
