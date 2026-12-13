use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_create_table_without_a_schema_points_to_its_name() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    ok(&mut client, "SET search_path = nosuch_schema");
    for (sql, target) in [
        ("CREATE TABLE n4 (a int)", "n4"),
        (
            "CREATE UNLOGGED TABLE IF NOT EXISTS /* 日本語 */ \"Café\" (a int)",
            "\"Café\"",
        ),
    ] {
        let position = sql[..sql.find(target).unwrap()].chars().count() + 1;
        assert_eq!(
            refused(&mut client, sql),
            (
                "3F000".into(),
                "no schema has been selected to create in".into(),
                Some(position.to_string()),
            ),
            "{sql}",
        );
    }
}
