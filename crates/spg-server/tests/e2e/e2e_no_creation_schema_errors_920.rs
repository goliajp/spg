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
    assert_eq!(
        refused(&mut client, "CREATE TABLE nosuch_schema.explicit (a int)").0,
        "3F000"
    );
    ok(&mut client, "CREATE TABLE public.explicit (a int)");
    assert_eq!(
        ok(
            &mut client,
            "SELECT relname FROM pg_class WHERE relname IN ('n4', 'Café', 'explicit')",
        ),
        ["explicit"]
    );
}

#[test]
fn old_wal_creates_relations_in_public_when_the_path_has_no_schema() {
    let dir = unique_dir();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/creation-schema/910-wal/d.wal");
    // 9.1.0 committed the unqualified table and view under a nonexistent search path
    std::fs::copy(fixture, dir.join("d.wal")).unwrap();

    for checkpoint in [false, true, false] {
        let (child, mut client) = start(&dir);
        let _child = ChildGuard(child);
        assert_eq!(
            ok(&mut client, "SELECT a FROM public.archived_table"),
            ["9"]
        );
        assert_eq!(ok(&mut client, "SELECT a FROM public.archived_view"), ["7"]);
        assert_eq!(
            ok(
                &mut client,
                "SELECT (r).a IS NULL, coalesce((r).a, '<NULL>')
                 FROM public.archived_rows ORDER BY (r).a NULLS FIRST",
            ),
            ["t|<NULL>", "f|", "f|text"]
        );
        assert_eq!(
            ok(&mut client, "SELECT count(*) FROM spg_wal_quarantine"),
            ["0"]
        );
        if checkpoint {
            ok(&mut client, "CHECKPOINT");
        }
    }
}
