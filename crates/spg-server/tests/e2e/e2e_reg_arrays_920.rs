//! 9.2.0 — an array of reg* values keeps its type.
//!
//! `ARRAY[c]` of a regclass column printed the oid and called itself
//! `bigint[]`; `array_agg(c)` printed names but called itself `text[]`;
//! `'{t3,r}'::regclass[]` kept the literal text, so `'{bogus}'::regclass[]`
//! succeeded and a subscript of one was `text`. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_array_of_reg_values_keeps_its_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t3 (a int)",
        "CREATE TABLE r (c regclass, p regproc, ty regtype, n regnamespace)",
        "INSERT INTO r VALUES ('t3', 'now', 'int4', 'public')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT ARRAY[c], pg_typeof(ARRAY[c]) FROM r",
            "{t3}|regclass[]",
        ),
        (
            "SELECT array_agg(c), pg_typeof(array_agg(c)) FROM r",
            "{t3}|regclass[]",
        ),
        (
            "SELECT ARRAY[p], ARRAY[ty], ARRAY[n] FROM r",
            "{now}|{integer}|{public}",
        ),
        (
            "SELECT pg_typeof(ARRAY[p]), pg_typeof(ARRAY[ty]), pg_typeof(ARRAY[n]) FROM r",
            "regproc[]|regtype[]|regnamespace[]",
        ),
        (
            "SELECT '{t3,r}'::regclass[], pg_typeof('{t3,r}'::regclass[])",
            "{t3,r}|regclass[]",
        ),
        (
            "SELECT ('{t3,r}'::regclass[])[2], pg_typeof(('{t3,r}'::regclass[])[2])",
            "r|regclass",
        ),
        (
            "SELECT string_agg(x::text, ' ') FROM unnest('{t3,r}'::regclass[]) x",
            "t3 r",
        ),
        (
            "SELECT ARRAY[c]::oid[] = ARRAY['t3'::regclass::oid] FROM r",
            "t",
        ),
        (
            "SELECT ARRAY[c]::text, ARRAY[c]::text[] FROM r",
            "{t3}|{t3}",
        ),
        ("SELECT 't3'::regclass = ANY('{t3,r}'::regclass[])", "t"),
        ("SELECT array_to_string(ARRAY[c], ',') FROM r", "t3"),
        (
            "SELECT ARRAY['int4'::regtype, 'text'::regtype]",
            "{integer,text}",
        ),
        (
            "SELECT '{now,pi}'::regproc[], '{int4,text}'::regtype[], '{public}'::regnamespace[]",
            "{now,pi}|{integer,text}|{public}",
        ),
        ("SELECT ARRAY['t3'::regclass] < ARRAY['r'::regclass]", "t"),
        (
            "SELECT count(*) FROM (SELECT ARRAY[c] AS x FROM r \
             UNION ALL SELECT ARRAY['t3'::regclass]) s GROUP BY x",
            "2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let e = err(&mut s, "SELECT '{bogus}'::regclass[]");
    assert!(e.starts_with("42P01 "), "{e}");
    let e = err(&mut s, "SELECT '{nosuchtype}'::regtype[]");
    assert!(e.starts_with("42704 "), "{e}");
    // the elements read as their objects' names now
    ok(&mut s, "ALTER TABLE t3 RENAME TO t3b");
    assert_eq!(one(&mut s, "SELECT ARRAY[c] FROM r"), "{t3b}");
    // one object, one group, whatever name each value read as
    for sql in [
        "SELECT count(*) FROM (SELECT ARRAY[c] AS x FROM r \
         UNION ALL SELECT ARRAY['t3b'::regclass]) s GROUP BY x",
        "SELECT count(*) FROM (SELECT c AS x FROM r UNION ALL SELECT 't3b'::regclass) s GROUP BY x",
    ] {
        assert_eq!(one(&mut s, sql), "2", "{sql}");
    }
    ok(&mut s, "PREPARE ps(int) AS SELECT $1");
    assert_eq!(
        one(
            &mut s,
            "SELECT parameter_types, pg_typeof(parameter_types) \
             FROM pg_prepared_statements WHERE name = 'ps'"
        ),
        "{integer}|regtype[]"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What an array function does with one: concatenation, appending,
/// slicing and JSON keep the elements; and a slice of any array type
/// works, where only text, int and bigint arrays could be sliced.
#[test]
fn array_functions_keep_reg_elements_and_any_array_slices() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t3 (a int)",
        "CREATE TABLE r (c regclass)",
        "INSERT INTO r VALUES ('t3')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT ARRAY[c] || ARRAY['r'::regclass] FROM r", "{t3,r}"),
        ("SELECT ARRAY[c] || 'r'::regclass FROM r", "{t3,r}"),
        (
            "SELECT array_append(ARRAY[c], 'r'::regclass), array_prepend('r'::regclass, ARRAY[c]) FROM r",
            "{t3,r}|{r,t3}",
        ),
        (
            "SELECT array_cat(ARRAY[c], ARRAY['r'::regclass]) FROM r",
            "{t3,r}",
        ),
        ("SELECT ('{t3,r}'::regclass[])[1:1]", "{t3}"),
        ("SELECT to_json(ARRAY[c]) FROM r", "[\"t3\"]"),
        ("SELECT ARRAY[1259]::regclass[]", "{pg_class}"),
        (
            "SELECT ('{t,f,t}'::bool[])[2:3], ('{2020-01-01,2021-01-01}'::date[])[1:1], \
             (ARRAY[1.5::numeric,2.5])[2:2], ('{a,b,c}'::varchar[])[:2]",
            "{f,t}|{2020-01-01}|{2.5}|{a,b}",
        ),
        (
            "SELECT (ARRAY[interval '1 day', interval '2 days'])[2:]",
            "{\"2 days\"}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
