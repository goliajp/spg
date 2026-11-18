//! Arrays of an enum written as `ARRAY[…]` compare by the enum's
//! declaration order, as do `greatest` and `least` over arrays of one, where
//! SPG compared the label text; and an untyped literal beside a value of the
//! enum is read as one, so a label it does not have is refused with the
//! cursor at the literal, as it is for an element of any array literal.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn enum_arrays_follow_the_declaration_order() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create type mood as enum ('sad', 'ok', 'happy')",
        "create table es (id int, a mood, b mood)",
        "insert into es values (1, 'happy', 'sad'), (2, 'ok', null), (3, null, null)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select array['happy'::mood] > array['sad'::mood], \
             array['ok'::mood] < array['ok'::mood, 'sad']",
            vec!["t|t"],
        ),
        (
            "select greatest('{happy}'::mood[], '{sad}'::mood[]), \
             least('{happy}'::mood[], '{sad}'), greatest('happy'::mood, 'sad')",
            vec!["{happy}|{sad}|happy"],
        ),
        (
            "select id, greatest(array[a], array[b]), least(array[a, b], array['ok'::mood]) \
             from es order by id",
            vec!["1|{happy}|{ok}", "2|{NULL}|{ok}", "3|{NULL}|{ok}"],
        ),
        (
            // a NULL element sorts after every label
            "select id from es where array[a] > array['ok'::mood] order by id",
            vec!["1", "3"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for (sql, literal) in [
        ("select greatest('happy'::mood, 'zzz')", "'zzz'"),
        ("select array['zzz', 'ok'::mood]", "'zzz'"),
        ("select '{happy}'::mood[] > '{zzz}'", "'{zzz}'"),
        ("select least('{happy}'::mood[], '{ok,zzz}')", "'{ok,zzz}'"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("22P02"), "{sql}");
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("invalid input value for enum mood: \"zzz\""),
            "{sql}"
        );
        let at = sql.find(literal).unwrap() + 1;
        assert_eq!(field(&e.body, b'P'), Some(at.to_string()), "{sql}");
    }
}

#[test]
fn a_bad_array_literal_element_points_at_the_literal() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table ai (a int[])");
    for (sql, literal, msg) in [
        ("select '{1,zzz}'::int[]", "'{1,zzz}'", "integer: \"zzz\""),
        ("select array[1] || '{zzz}'", "'{zzz}'", "integer: \"zzz\""),
        (
            "select '{2024-01-01,zzz}'::date[]",
            "'{2024",
            "date: \"zzz\"",
        ),
        (
            "insert into ai values ('{1,zzz}')",
            "'{1,zzz}'",
            "integer: \"zzz\"",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            field(&e.body, b'M'),
            Some(format!("invalid input syntax for type {msg}")),
            "{sql}"
        );
        let at = sql.find(literal).unwrap() + 1;
        assert_eq!(field(&e.body, b'P'), Some(at.to_string()), "{sql}");
    }
}
