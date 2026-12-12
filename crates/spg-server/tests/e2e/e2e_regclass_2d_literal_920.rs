use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn nested_regclass_literal_preserves_shape_and_elements() {
    let dir = unique_dir();
    let (child, mut session) = start(&dir);
    let _child = ChildGuard(child);
    assert_eq!(
        one(&mut session, "SELECT '{{pg_class,pg_type}}'::regclass[]"),
        "{{pg_class,pg_type}}"
    );
    assert_eq!(
        one(
            &mut session,
            "SELECT array_dims(a), pg_typeof(a), a[1][2] \
             FROM (SELECT '{{pg_class,pg_type}}'::regclass[] AS a) AS v"
        ),
        "[1:1][1:2]|regclass[]|pg_type"
    );
}

#[test]
fn explicit_bounds_of_a_regclass_literal_are_preserved() {
    let dir = unique_dir();
    let (child, mut session) = start(&dir);
    let _child = ChildGuard(child);
    assert_eq!(
        one(
            &mut session,
            "SELECT array_dims(a), a[0][2] FROM \
             (SELECT '[0:0][1:2]={{pg_class,pg_type}}'::regclass[] AS a) AS v"
        ),
        "[0:0][1:2]|pg_type"
    );
}
