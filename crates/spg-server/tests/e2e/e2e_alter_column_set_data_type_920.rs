use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn set_data_type_supports_both_column_spellings_and_using() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    ok(&mut client, "CREATE TABLE t (a int, b text)");
    ok(&mut client, "INSERT INTO t VALUES (7, '5')");
    ok(
        &mut client,
        "ALTER TABLE t ALTER a SET DATA TYPE bigint,          ALTER COLUMN b SET DATA TYPE integer USING b::integer + a",
    );
    assert_eq!(
        ok(
            &mut client,
            "SELECT a, b, pg_typeof(a), pg_typeof(b) FROM t"
        ),
        ["7|12|bigint|integer"]
    );
    ok(
        &mut client,
        "ALTER TABLE t ALTER COLUMN b SET DATA TYPE varchar(3)",
    );
    assert_eq!(
        ok(
            &mut client,
            "SELECT data_type, character_maximum_length FROM information_schema.columns              WHERE table_schema = current_schema() AND table_name = 't' AND column_name = 'b'",
        ),
        ["character varying|3"]
    );
}

#[test]
fn unknown_or_incomplete_set_subclauses_are_syntax_errors() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    ok(&mut client, "CREATE TABLE t (a int)");
    for suffix in [
        "SET garbage words here",
        "SET;",
        "SET DATA bigint",
        "SET DATA TYPE;",
    ] {
        let sql = format!("ALTER TABLE t ALTER COLUMN a {suffix}");
        let error = q(&mut client, &sql).expect_err(&sql);
        assert!(error.starts_with("42601 "), "{sql}: {error}");
    }
}
