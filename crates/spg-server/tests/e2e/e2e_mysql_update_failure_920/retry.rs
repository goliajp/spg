use std::time::Duration;

use crate::common::wait_until;
use crate::e2e_mysql_nonstrict_update_null_920::{read_counts, rows, warned};
use crate::e2e_mysqlwire_query::{exec_ok, query_scalar, send_query};
use crate::e2e_table_locks_920::ok;

pub(super) fn check(lock_original: &str, expected_second: &str) {
    let (_guard, mut pg, mut my) = super::both();
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, n INT NOT NULL, u INT, \
         first_marker INT NOT NULL, second_marker INT NOT NULL)",
        "INSERT INTO t VALUES (1, 17, 1, 41, 42), (2, 18, 1, 41, 42), (3, 19, 9, 41, 42)",
        "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
    ] {
        exec_ok(&mut my, sql);
    }
    let waiter = query_scalar(&mut my, "SELECT CONNECTION_ID()");
    ok(&mut pg, "BEGIN ISOLATION LEVEL READ COMMITTED");
    ok(&mut pg, lock_original);
    ok(&mut pg, "UPDATE t SET u = 1 WHERE id = 3");
    send_query(
        &mut my,
        "UPDATE t SET n = IF(id = 3, NULL, n + 1), \
         first_marker = IF(id = 1, NULL, first_marker), \
         second_marker = IF(id = 2, NULL, second_marker) WHERE u = 1",
    );
    let blocking = format!("SELECT pg_blocking_pids({waiter}) = ARRAY[pg_backend_pid()]");
    assert!(
        wait_until(Duration::from_secs(10), || ok(&mut pg, &blocking) == ["t"]),
        "`{lock_original}` did not block the MySQL UPDATE"
    );
    ok(&mut pg, "COMMIT");

    let counts = read_counts(&mut my);
    let mut warnings = rows(&mut my, "SHOW WARNINGS");
    warnings.sort_unstable();
    let after = rows(
        &mut my,
        "SELECT id, n, u, first_marker, second_marker FROM t ORDER BY id",
    );
    assert_eq!(
        (counts, warnings, after),
        (
            (2, 2, 2, 2),
            warned(&["first_marker", "second_marker"]),
            ["1|18|1|0|42", expected_second, "3|19|1|41|42"]
                .map(str::to_owned)
                .to_vec(),
        ),
        "{lock_original}"
    );
}
