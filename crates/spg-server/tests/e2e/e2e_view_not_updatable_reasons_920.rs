//! 9.2.0 — why a view is not automatically updatable, in PostgreSQL
//! 18.6's words and order: HAVING, aggregate, window and set-returning
//! outputs each have their own reason, checked before whether the view
//! reads one table, and a check option on such a view is refused before
//! its value is read. SPG said `This view shape is not auto-updatable in
//! SPG` or the wrong reason, read the value first, and refused a scalar
//! subquery column PG keeps updatable.

use crate::e2e_copy_903::ok;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

const NOT_UPDATABLE: &str = "WITH CHECK OPTION is supported only on automatically updatable views";

#[test]
fn a_view_says_why_it_is_not_updatable() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int)");
    let err = |s: &mut std::net::TcpStream, sql: &str| {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let f = |c| field(&e.body, c);
        (f(b'C'), f(b'M'), f(b'D'), f(b'H'))
    };
    for (sql, hint) in [
        (
            "CREATE VIEW v1 AS SELECT count(*) FROM t WITH CHECK OPTION",
            "aggregate functions",
        ),
        (
            "CREATE VIEW v6 AS SELECT count(*) WITH CHECK OPTION",
            "aggregate functions",
        ),
        (
            "CREATE VIEW v3 AS SELECT 1 AS x FROM t HAVING true WITH CHECK OPTION",
            "HAVING",
        ),
        (
            "CREATE VIEW v4 AS SELECT a, row_number() OVER () FROM t WITH CHECK OPTION",
            "window functions",
        ),
        (
            "CREATE VIEW v5 AS SELECT a, generate_series(1, 2) FROM t WITH CHECK OPTION",
            "set-returning functions",
        ),
        (
            "CREATE VIEW vv WITH (check_option = bad) AS SELECT 1",
            "single table or view",
        ),
    ] {
        let (code, msg, _, h) = err(&mut s, sql);
        assert_eq!(code.as_deref(), Some("0A000"), "{sql}");
        assert_eq!(msg.as_deref(), Some(NOT_UPDATABLE), "{sql}");
        assert!(
            h.as_deref().is_some_and(|h| h.contains(hint)),
            "{sql}: {h:?}"
        );
    }
    let (code, msg, detail, _) = err(
        &mut s,
        "CREATE VIEW vw WITH (check_option = bad) AS SELECT a FROM t",
    );
    assert_eq!(code.as_deref(), Some("22023"));
    assert_eq!(
        msg.as_deref(),
        Some("invalid value for enum option \"check_option\": bad")
    );
    assert_eq!(
        detail.as_deref(),
        Some("Valid values are \"local\" and \"cascaded\".")
    );
    ok(
        &mut s,
        "CREATE VIEW v9 AS SELECT (SELECT 1) AS s, a FROM t WITH CHECK OPTION",
    );
    ok(&mut s, "CREATE VIEW w1 AS SELECT count(*) FROM t");
    let (_, msg, detail, _) = err(&mut s, "INSERT INTO w1 VALUES (1)");
    assert_eq!(msg.as_deref(), Some("cannot insert into view \"w1\""));
    assert_eq!(
        detail.as_deref(),
        Some("Views that return aggregate functions are not automatically updatable.")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
