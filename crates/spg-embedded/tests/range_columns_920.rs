//! 9.2.0 — a range or multirange column has its type's oid in
//! pg_attribute, and a multirange is written from an INSERT … SELECT.
//! The oid was 0, so pg_dump wrote `r ,` for the column (9.1.0) and the
//! dump could not be restored; and a multirange's type name came out as
//! its range's in upper case, so `INSERT … SELECT` of one was read as a
//! range and refused. information_schema names each by its typname
//! (`udt_name`), where SPG said text. Expected values are PostgreSQL 18.6's.

#[path = "common/mod.rs"]
mod common;

use spg_embedded::Database;
use spg_storage::Value;

fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_range_column_is_typed_and_written_as_postgresql_does() {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-range-columns-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut db = Database::open_path(dir.join("d.spgdb")).unwrap();
    for sql in [
        "CREATE TABLE rg (k int, r int4range, m int4multirange, d daterange, n nummultirange)",
        "INSERT INTO rg (k, m) SELECT 1, '{[2,3)}'::int4multirange",
        "INSERT INTO rg (k, m) SELECT 2, range_agg(int4range(2 * g, 2 * g + 1)) \
         FROM generate_series(1, 3) g",
        "INSERT INTO rg (k, m) VALUES (3, (SELECT '{[4,5)}'::int4multirange))",
        "INSERT INTO rg (k, r, d, n) SELECT 4, int4range(1, 5), \
         daterange('2020-01-01', '2020-02-01'), nummultirange(numrange(1.5, 2.5))",
    ] {
        db.execute(sql).unwrap();
    }
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(k || ':' || coalesce(r::text, '-') || '/' || coalesce(m::text, '-') \
             || '/' || coalesce(d::text, '-') || '/' || coalesce(n::text, '-'), ' ' ORDER BY k) \
             FROM rg"
        ),
        "1:-/{[2,3)}/-/- 2:-/{[2,3),[4,5),[6,7)}/-/- 3:-/{[4,5)}/-/- \
         4:[1,5)/-/[2020-01-01,2020-02-01)/{[1.5,2.5)}"
    );
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(attname || ' ' || atttypid || ' ' || format_type(atttypid, atttypmod), \
             ', ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'rg'::regclass AND attnum > 0"
        ),
        "k 23 integer, r 3904 int4range, m 4451 int4multirange, d 3912 daterange, \
         n 4532 nummultirange"
    );
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(data_type, ', ' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'rg'"
        ),
        "integer, int4range, int4multirange, daterange, nummultirange"
    );
    db.execute("CREATE TABLE ug (p point, i inet, y money, t tsvector, x xml)")
        .unwrap();
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(udt_name, ', ' ORDER BY table_name, ordinal_position) \
             FROM information_schema.columns WHERE table_name IN ('rg', 'ug')"
        ),
        "int4, int4range, int4multirange, daterange, nummultirange, \
         point, inet, money, tsvector, xml"
    );
    // a value of another type is refused by PostgreSQL's assignment rule
    for (sql, refused) in [
        (
            "INSERT INTO rg (r) VALUES (1)",
            "column \"r\" is of type int4range but expression is of type integer",
        ),
        (
            "INSERT INTO rg (m) SELECT int4range(1, 2)",
            "column \"m\" is of type int4multirange but expression is of type int4range",
        ),
        (
            "INSERT INTO rg (m) SELECT nummultirange(numrange(1, 2))",
            "column \"m\" is of type int4multirange but expression is of type nummultirange",
        ),
        (
            "SELECT 1::int4range",
            "cannot cast type integer to int4range",
        ),
        ("SELECT 1::point", "cannot cast type integer to point"),
    ] {
        let e = format!("{}", db.execute(sql).unwrap_err());
        assert!(e.contains(refused), "{sql}: {e}");
    }
    for sql in [
        "INSERT INTO rg (k, r) VALUES (5, '[1,2)')",
        "INSERT INTO rg (k, m) SELECT 6, int4range(1, 2)::int4multirange",
    ] {
        db.execute(sql).unwrap();
    }
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(coalesce(r::text, m::text), ' ' ORDER BY k) FROM rg WHERE k > 4"
        ),
        "[1,2) {[1,2)}"
    );
}
