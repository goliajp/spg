use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

#[test]
fn numeric_when_in_a_filter() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE t (a INT)");
    exec_ok(&mut s, "INSERT INTO t VALUES (1), (0), (-1), (NULL)");
    assert_eq!(
        query_rows(&mut s, "SELECT a FROM t WHERE CASE WHEN 1 THEN a END = 1"),
        [vec![Some("1".into())]]
    );
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT a FROM t WHERE CASE WHEN a THEN TRUE END ORDER BY a"
        ),
        [vec![Some("-1".into())], vec![Some("1".into())]]
    );
}

#[test]
fn numeric_when_in_a_grouped_projection() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE t (a INT, b INT UNSIGNED)");
    exec_ok(&mut s, "INSERT INTO t VALUES (1, 2), (0, 3)");
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT a, CASE WHEN 1 THEN b END, CASE WHEN a THEN MAX(b) END, \
             CASE WHEN 0.5 THEN MAX(b) END FROM t GROUP BY a, b ORDER BY a"
        ),
        [
            vec![Some("0".into()), Some("3".into()), None, Some("3".into())],
            vec![
                Some("1".into()),
                Some("2".into()),
                Some("2".into()),
                Some("2".into())
            ],
        ]
    );
}
