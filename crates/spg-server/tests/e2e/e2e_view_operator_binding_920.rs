//! 9.2.0 — a view binds the user operator its operand types reached when
//! it was made, also where a symbol has several operators.
//!
//! With `s1.###` taking (int, int) and (text, text) and `s2.###` taking
//! (int, int), a view made under `s1, s2, public` kept `a ### 5` bare: under
//! `s2, s1, public` it ran s2's operator, with only public on the path the
//! operator did not exist, and `DROP OPERATOR s1.### (int, int)` dropped the
//! one the view used. Expected values are PostgreSQL 18.6's for the same
//! statements; each state is read again after the server is killed, and
//! after a checkpoint and another kill.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const VOP_OFF_PATH: &str = " SELECT (a OPERATOR(s1.###) 5) AS x,\n    \
                            (t OPERATOR(s1.###) 'z'::text) AS y\n   FROM ot;";

#[test]
fn a_view_keeps_the_overloaded_operator_its_operands_reached() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE SCHEMA s2",
        "CREATE SCHEMA s3",
        "CREATE TABLE ot (a int, t text)",
        "INSERT INTO ot VALUES (3, 'q')",
        "CREATE FUNCTION s1.f_ii(int, int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT $1 + $2'",
        "CREATE FUNCTION s1.f_tt(text, text) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT $1 || $2'",
        "CREATE FUNCTION s2.f_ii(int, int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT $1 * $2'",
        "CREATE OPERATOR s1.### (LEFTARG = int, RIGHTARG = int, FUNCTION = s1.f_ii)",
        "CREATE OPERATOR s1.### (LEFTARG = text, RIGHTARG = text, FUNCTION = s1.f_tt)",
        "CREATE OPERATOR s2.### (LEFTARG = int, RIGHTARG = int, FUNCTION = s2.f_ii)",
        "SET search_path = s1, s2, public",
        "CREATE VIEW public.vop AS SELECT a ### 5 AS x, t ### 'z' AS y FROM public.ot",
        "CREATE VIEW public.vsub AS SELECT (SELECT o.a ### 1 FROM public.ot o \
         WHERE o.a ### 0 = ot.a) AS z, 2 ### 3 AS w FROM public.ot",
        "RESET search_path",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "SET search_path = s2, s1, public");
        assert_eq!(one(s, "SELECT * FROM public.vop"), "8|qz");
        assert_eq!(one(s, "SELECT * FROM public.vsub"), "4|5");
        ok(s, "SET search_path = ''");
        assert_eq!(one(s, "SELECT * FROM public.vop"), "8|qz");
        assert_eq!(one(s, "SELECT * FROM public.vsub"), "4|5");
        ok(s, "SET search_path = s1, s2, public");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.vop'::regclass)"),
            " SELECT (a ### 5) AS x,\n    (t ### 'z'::text) AS y\n   FROM ot;"
        );
        ok(s, "SET search_path = s2, s1, public");
        // s2 has no (text, text) operator: the path still reaches s1's by its symbol
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.vop'::regclass)"),
            " SELECT (a OPERATOR(s1.###) 5) AS x,\n    (t ### 'z'::text) AS y\n   FROM ot;"
        );
        ok(s, "SET search_path = ''");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.vsub'::regclass)"),
            " SELECT ( SELECT (o.a OPERATOR(s1.###) 1)\n           FROM public.ot o\n          \
             WHERE ((o.a OPERATOR(s1.###) 0) = ot.a)) AS z,\n    \
             (2 OPERATOR(s1.###) 3) AS w\n   FROM public.ot;"
        );
        ok(s, "RESET search_path");
        assert_eq!(one(s, "SELECT * FROM vop"), "8|qz");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('vop'::regclass)"),
            VOP_OFF_PATH
        );
        let (msg, detail) = err_detail(s, "DROP OPERATOR s1.### (int, int) RESTRICT");
        assert_eq!(
            msg,
            "2BP01 cannot drop operator s1.###(integer,integer) because other objects depend on it"
        );
        assert_eq!(
            detail,
            "view vop depends on operator s1.###(integer,integer)\n\
             view vsub depends on operator s1.###(integer,integer)"
        );
        let (msg, detail) = err_detail(s, "DROP OPERATOR s1.### (text, text)");
        assert!(msg.starts_with("2BP01 "), "{msg}");
        assert_eq!(detail, "view vop depends on operator s1.###(text,text)");
    });
    let mut s = reconnect(&dir);
    // a dependent view is named bare where the path reaches it
    ok(
        &mut s,
        "CREATE VIEW s3.vq AS SELECT a OPERATOR(s1.###) 1 AS q FROM public.ot",
    );
    let (_, detail) = err_detail(&mut s, "DROP OPERATOR s1.### (int, int)");
    assert!(detail.ends_with("\nview s3.vq depends on operator s1.###(integer,integer)"));
    ok(&mut s, "SET search_path = s3, public");
    let (_, detail) = err_detail(&mut s, "DROP OPERATOR s1.### (int, int)");
    assert!(detail.ends_with("\nview vq depends on operator s1.###(integer,integer)"));
    ok(&mut s, "DROP VIEW vq");
    ok(&mut s, "RESET search_path");
    ok(&mut s, "ALTER OPERATOR s1.### (text, text) SET SCHEMA s3");
    assert_eq!(one(&mut s, "SELECT * FROM vop"), "8|qz");
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('vop'::regclass)"),
        " SELECT (a OPERATOR(s1.###) 5) AS x,\n    \
         (t OPERATOR(s3.###) 'z'::text) AS y\n   FROM ot;"
    );
    let (_, detail) = err_detail(&mut s, "DROP OPERATOR s3.### (text, text)");
    assert_eq!(detail, "view vop depends on operator s3.###(text,text)");
    ok(&mut s, "DROP OPERATOR s2.### (int, int)");
    ok(&mut s, "DROP OPERATOR s1.### (int, int) CASCADE");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_class WHERE relname IN ('vop', 'vsub')"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn schema_cascade_removes_its_operators_and_cross_schema_views() {
    use crate::e2e_collations_920::notices;

    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA ops",
        "CREATE SCHEMA other",
        "CREATE FUNCTION ops.add(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
        "CREATE FUNCTION other.concat(text, text) RETURNS text LANGUAGE sql AS 'SELECT $1 || $2'",
        "CREATE FUNCTION other.mul(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 * $2'",
        "CREATE OPERATOR ops.### (LEFTARG = int, RIGHTARG = int, FUNCTION = ops.add)",
        "CREATE OPERATOR ops.### (LEFTARG = text, RIGHTARG = text, FUNCTION = other.concat)",
        "CREATE OPERATOR other.### (LEFTARG = int, RIGHTARG = int, FUNCTION = other.mul)",
        "CREATE VIEW other.v_both AS SELECT 2 OPERATOR(ops.###) 3 AS a,          'a'::text OPERATOR(ops.###) 'b'::text AS b",
        "CREATE VIEW other.v_int AS SELECT 2 OPERATOR(ops.###) 3 AS a",
        "CREATE VIEW other.v_child AS SELECT * FROM other.v_both",
        "CREATE VIEW other.v_keep AS SELECT 2 OPERATOR(other.###) 3 AS a",
    ] {
        ok(&mut s, sql);
    }
    let check_dropped = |s: &mut std::net::TcpStream| {
        assert_eq!(
            one(
                s,
                "SELECT nspname FROM pg_operator o JOIN pg_namespace n                     ON n.oid = o.oprnamespace WHERE oprname = '###'"
            ),
            "other"
        );
        assert_eq!(
            one(
                s,
                "SELECT relname FROM pg_class WHERE relname IN                     ('v_both', 'v_int', 'v_child', 'v_keep')"
            ),
            "v_keep"
        );
        assert_eq!(one(s, "SELECT * FROM other.v_keep"), "6");
    };

    for end in ["ROLLBACK", "COMMIT"] {
        ok(&mut s, "BEGIN");
        assert_eq!(
            notices(&mut s, "DROP SCHEMA ops CASCADE"),
            [(
                "drop cascades to 6 other objects".into(),
                "drop cascades to function ops.add(integer,integer)\n\
                 drop cascades to operator ops.###(integer,integer)\n\
                 drop cascades to view other.v_int\n\
                 drop cascades to operator ops.###(text,text)\n\
                 drop cascades to view other.v_both\n\
                 drop cascades to view other.v_child"
                    .into(),
            )]
        );
        check_dropped(&mut s);
        ok(&mut s, end);
        if end == "ROLLBACK" {
            assert_eq!(one(&mut s, "SELECT * FROM other.v_child"), "5|ab");
            assert_eq!(one(&mut s, "SELECT * FROM other.v_int"), "5");
        }
    }
    let mut child = across_restarts(&dir, child, check_dropped);
    child.kill().unwrap();
    child.wait().unwrap();
}
