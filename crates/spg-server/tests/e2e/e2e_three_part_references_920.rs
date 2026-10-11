//! 9.2.0 — `schema.table.column` names the FROM item of that schema only.
//! `SELECT s.lj.id FROM public.lj` answered 1, the schema written in front
//! ignored, and `SELECT public.sk.id FROM s.sk` answered as well; both are
//! PostgreSQL 18.6's `invalid reference to FROM-clause entry`. A catalog
//! relation named through its schema still binds.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_three_part_reference_names_its_schemas_item() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE lj (id int, val int, name text)",
        "CREATE TABLE s.sk (id int)",
        "INSERT INTO lj VALUES (1, 2, 'a')",
        "INSERT INTO s.sk VALUES (5)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT public.lj.id FROM lj", "1"),
        ("SELECT public.lj.id FROM public.lj", "1"),
        ("SELECT s.sk.id FROM s.sk", "5"),
        (
            "SELECT pg_catalog.pg_class.relname FROM pg_catalog.pg_class WHERE relname = 'lj'",
            "lj",
        ),
        (
            "SELECT information_schema.tables.table_name FROM information_schema.tables \
             WHERE table_name = 'lj'",
            "lj",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, table) in [
        ("SELECT s.lj.id FROM public.lj", "lj"),
        ("SELECT s.lj.nme FROM public.lj", "lj"),
        ("SELECT public.sk.id FROM s.sk", "sk"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42P01"), "{sql}");
        let msg = format!("invalid reference to FROM-clause entry for table \"{table}\"");
        assert_eq!(field(&e.body, b'M'), Some(msg), "{sql}");
        let detail = format!(
            "There is an entry for table \"{table}\", but it cannot be referenced from this \
             part of the query."
        );
        assert_eq!(field(&e.body, b'D'), Some(detail), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
