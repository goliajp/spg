//! Shaped array writes, upgrade replay, and the location of an input error.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn the_dimension_limit_points_at_the_array_text() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    let (code, _, position) = refused(&mut s, "SELECT '{{{{{{{1}}}}}}}'::int[]");
    assert_eq!(code, "54000");
    assert_eq!(position.as_deref(), Some("8"));

    let (code, _, position) = refused(&mut s, "SELECT ARRAY[[[[[[['a']]]]]]]");
    assert_eq!(code, "54000");
    assert_eq!(position, None);
}

#[test]
fn a_ragged_row_aborts_the_multirow_insert() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TABLE a (id int, v text[])");
    ok(&mut s, "INSERT INTO a VALUES (1, ARRAY[[['a']]])");
    let (code, _, _) = refused(
        &mut s,
        "INSERT INTO a VALUES (2, ARRAY[[['b']]]), (3, ARRAY[[['c']],[['d','e']]])",
    );
    assert_eq!(code, "2202E");
    assert_eq!(ok(&mut s, "SELECT id, v FROM a ORDER BY id"), ["1|{{{a}}}"]);
}

#[test]
fn replay_retains_the_values_written_by_each_release() {
    let dir = unique_dir();
    // captured on 9.1.0 after SIGKILL and before any checkpoint
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/shaped-assignment/910-wal/d.wal");
    std::fs::copy(fixture, dir.join("d.wal")).unwrap();

    let nested = "SELECT array_ndims(v), v FROM nested_upgrade ORDER BY id";
    let timed = "SELECT array_ndims(v), v FROM timed_upgrade ORDER BY id";
    let old_nested = r#"1|{"TextArray2D([[Some(\"a\")]])"}"#;
    let old_timed = r#"1|{"2024-01-01 01:02:03.456"}"#;
    let (child, mut s) = start(&dir);
    let mut child = ChildGuard(child);
    assert_eq!(ok(&mut s, nested), [old_nested]);
    assert_eq!(ok(&mut s, timed), [old_timed]);
    ok(
        &mut s,
        "INSERT INTO nested_upgrade VALUES (2, ARRAY[[['a']]])",
    );
    ok(
        &mut s,
        "INSERT INTO timed_upgrade VALUES (2, ARRAY[[[TIMESTAMP '2024-01-01 01:02:03.456']]])",
    );
    child.0.kill().unwrap();
    child.0.wait().unwrap();

    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    assert_eq!(ok(&mut s, nested), [old_nested, "3|{{{a}}}"]);
    assert_eq!(
        ok(&mut s, timed),
        [old_timed, r#"3|{{{"2024-01-01 01:02:03.46"}}}"#]
    );
}
