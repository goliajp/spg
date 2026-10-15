//! 9.2.0 — the settings that name server files and libraries
//! (`data_directory`, `hba_file`, …) are examined only by a superuser or a
//! member of `pg_read_all_settings` or `pg_monitor`: `SHOW` and
//! `current_setting` refuse anyone else and `pg_settings` leaves them out.
//! `is_superuser` answers for the current role. SPG showed every setting to
//! everyone and answered `on` for `is_superuser` after any SET ROLE.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn server_file_settings_are_for_privileged_roles() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE s1",
        "CREATE ROLE s2",
        "GRANT pg_monitor TO s2",
        "SET ROLE s1",
    ] {
        ok(&mut s, sql);
    }
    let refusal = (
        String::from("42501 permission denied to examine \"data_directory\""),
        String::from(
            "Only roles with privileges of the \"pg_read_all_settings\" role may examine this parameter.",
        ),
    );
    for sql in [
        "SHOW data_directory",
        "SELECT current_setting('data_directory')",
        "SELECT current_setting('data_directory', true)",
    ] {
        assert_eq!(err_detail(&mut s, sql), refusal, "{sql}");
    }
    let listed = "SELECT count(*) FROM pg_settings \
                  WHERE name IN ('data_directory', 'hba_file', 'work_mem')";
    assert_eq!(one(&mut s, listed), "1");
    let shown = ok(&mut s, "SHOW ALL");
    assert!(shown.iter().all(|r| !r.starts_with("data_directory|")));
    assert_eq!(one(&mut s, "SHOW is_superuser"), "off");
    assert_eq!(one(&mut s, "SELECT current_setting('is_superuser')"), "off");
    for sql in ["RESET ROLE", "SET ROLE s2"] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, listed), "3");
    ok(&mut s, "SHOW data_directory");
    ok(&mut s, "RESET ROLE");
    assert_eq!(one(&mut s, "SHOW is_superuser"), "on");
    child.kill().unwrap();
    child.wait().unwrap();
}
