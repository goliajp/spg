//! 9.2.0 — built-ins given a FROM item's whole row with other arguments.
//! `jsonb_populate_record(b, '{"x": 5}')` was refused as no such function;
//! `array_append`, `array_prepend` and `array_cat` failed on an array of
//! rows; `row_to_json(b, 'true')` ignored the flag, and
//! `row_to_json(b, 1)`, which PostgreSQL 18.6 refuses (no integer to
//! boolean cast is implicit), was taken. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_whole_row_with_other_arguments() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE fa (x int, y text)",
        "INSERT INTO fa VALUES (1, 'p')",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT jsonb_populate_record(b, '{\"x\": 5}') FROM fa b",
            "(5,p)",
        ),
        (
            "SELECT json_populate_record(b, '{\"x\": 5}') FROM fa b",
            "(5,p)",
        ),
        (
            "SELECT jsonb_populate_record(b, '{\"x\": 5}'::jsonb) FROM fa b",
            "(5,p)",
        ),
        (
            "SELECT array_append(array[b], b) FROM fa b",
            "{\"(1,p)\",\"(1,p)\"}",
        ),
        (
            "SELECT array_prepend(b, array[b]) FROM fa b",
            "{\"(1,p)\",\"(1,p)\"}",
        ),
        (
            "SELECT array_cat(array[b], array[b]) FROM fa b",
            "{\"(1,p)\",\"(1,p)\"}",
        ),
        (
            "SELECT row_to_json(b, 'true') FROM fa b",
            "{\"x\":1,\n \"y\":\"p\"}",
        ),
        (
            "SELECT row_to_json(b, 'f') FROM fa b",
            "{\"x\":1,\"y\":\"p\"}",
        ),
        (
            "SELECT row_to_json(b, 'abc') FROM fa b",
            "ERROR:  22P02: invalid input syntax for type boolean: \"abc\"",
        ),
        (
            "SELECT row_to_json(b, 1) FROM fa b",
            "ERROR:  42883: function row_to_json(fa, integer) does not exist\nHINT:  No function \
             matches the given name and argument types. You might need to add explicit type casts.",
        ),
        // a built-in taking any value takes the row beside typed arguments
        (
            "SELECT concat(b, 1), num_nonnulls(b, 1), json_build_array(b, 1) FROM fa b",
            "(1,p)1|2|[{\"x\":1,\"y\":\"p\"}, 1]",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
