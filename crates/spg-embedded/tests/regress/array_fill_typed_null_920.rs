//! 9.2.0 — `array_fill` of a NULL whose type the call states is an array
//! of that type, a column's NULL too: SPG answered text[] for
//! `array_fill(null::int, array[2])`. Expected values are PostgreSQL
//! 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_typed_null_fills_an_array_of_its_type() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE af (i int, t text)").unwrap();
    db.execute("INSERT INTO af VALUES (NULL, NULL), (4, 'x')")
        .unwrap();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT pg_typeof(array_fill(null::int, array[2]))::text || ' ' || array_fill(null::int, array[2])::text",
            "integer[] {NULL,NULL}",
        ),
        (
            "SELECT pg_typeof(array_fill(null::text, array[3]))::text || ' ' || array_fill(null::text, array[3])::text",
            "text[] {NULL,NULL,NULL}",
        ),
        (
            "SELECT pg_typeof(array_fill(null::date, array[1]))::text",
            "date[]",
        ),
        (
            "SELECT array_fill(null::int, array[0])::text || ' ' || array_fill(null::int, array[2,0])::text",
            "{} {}",
        ),
        (
            "SELECT (array_fill(null::int, array[2]) = '{NULL,NULL}'::int[])::text",
            "true",
        ),
        (
            "SELECT string_agg(pg_typeof(array_fill(i, array[2]))::text || ' ' \
             || array_fill(i, array[2])::text || ' ' || array_fill(t, array[2])::text, '; ' \
             ORDER BY i NULLS FIRST) FROM af",
            "integer[] {NULL,NULL} {NULL,NULL}; integer[] {4,4} {x,x}",
        ),
    ] {
        let got = db.query(sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
