//! 9.2.0 — a table's row type takes its columns' modifiers, but a
//! statement a release before 9.2.0 logged replays as that release ran it,
//! fitting a value of a row type to no modifier. A stored record read back
//! is never fitted again: PostgreSQL never changes a stored value on read,
//! in a select list, a join key or anywhere else.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("{sql}: expected rows");
    };
    rows.iter()
        .map(|r| {
            r.values
                .iter()
                .map(spg_engine::eval::value_to_text)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect::<Vec<_>>()
        .join(",")
}

const ROW: &str = "ROW('2020-01-01 00:00:00.123456', ARRAY['abcdef'])";
// the same record as an array element's text
const RECORD: &str = "\"(\\\"2020-01-01 00:00:00.123456\\\",{abcdef})\"";

/// What an older release committed: records of `a` it fitted to nothing.
fn older() -> Engine {
    let mut e = Engine::new();
    e.execute("CREATE TABLE a (ts timestamp(2), v varchar(3)[])")
        .unwrap();
    e.execute("CREATE TABLE b (k int, r a)").unwrap();
    e.execute("CREATE TABLE ar (k int, xs a[])").unwrap();
    e.replay_as_older_release(true);
    for sql in [
        format!("INSERT INTO b VALUES (1, {ROW})"),
        format!("INSERT INTO ar VALUES (1, '{{{RECORD}}}')"),
        format!("INSERT INTO ar VALUES (2, '{{{RECORD}}}')"),
    ] {
        e.execute(&sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e.replay_as_older_release(false);
    e
}

#[test]
fn an_older_release_fits_a_row_type_to_no_modifier() {
    let mut e = older();
    let stored = "(\"2020-01-01 00:00:00.123456\",{abcdef})";
    assert_eq!(one(&mut e, "SELECT r FROM b"), stored);
    // this release fits the same statement, as PostgreSQL 18.6 does
    let err = e
        .execute(&format!("INSERT INTO b VALUES (2, {ROW})"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("value too long for type character varying(3)"),
        "{err}"
    );
    let cast = format!("SELECT {ROW}::a");
    assert_eq!(one(&mut e, &cast), "(\"2020-01-01 00:00:00.12\",{abc})");
}

#[test]
fn a_stored_array_of_records_reads_back_as_stored() {
    let mut e = older();
    assert_eq!(
        one(&mut e, "SELECT k, xs FROM ar ORDER BY k"),
        format!("1|{{{RECORD}}},2|{{{RECORD}}}")
    );
    assert_eq!(
        one(&mut e, "SELECT (xs[1]).ts, (xs[1]).v FROM ar WHERE k = 1"),
        "2020-01-01 00:00:00.123456|{abcdef}"
    );
    let join = "SELECT x.k, y.k FROM ar x JOIN ar y ON x.xs = y.xs ORDER BY 1, 2";
    assert_eq!(one(&mut e, join), "1|1,1|2,2|1,2|2");
}

/// A derived table hands the join its records as read; the stored side's
/// records have to be read the same way to meet them.
#[test]
fn a_stored_array_of_records_joins_a_derived_table_by_its_fields() {
    let mut e = older();
    let join = "SELECT x.k, y.k FROM ar x \
                JOIN (SELECT k, xs FROM ar OFFSET 0) y ON x.xs = y.xs ORDER BY 1, 2";
    assert_eq!(one(&mut e, join), "1|1,1|2,2|1,2|2");
}

/// A unique key compares a stored record as stored: one an older release
/// kept at `.123456` is not the key a new `.12` record is, though fitting
/// it to `timestamp(2)` would make it so.
#[test]
fn a_unique_key_reads_a_stored_record_as_stored() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE n (ts timestamp(2))").unwrap();
    e.execute("CREATE TABLE u (k int, xs n[] UNIQUE)").unwrap();
    e.replay_as_older_release(true);
    e.execute("INSERT INTO u VALUES (1, '{\"(\\\"2020-01-01 00:00:00.123456\\\")\"}')")
        .unwrap();
    e.replay_as_older_release(false);
    e.execute("INSERT INTO u VALUES (2, '{\"(\\\"2020-01-01 00:00:00.12\\\")\"}')")
        .unwrap();
    assert_eq!(
        one(&mut e, "SELECT k, xs FROM u ORDER BY k"),
        "1|{\"(\\\"2020-01-01 00:00:00.123456\\\")\"},2|{\"(\\\"2020-01-01 00:00:00.12\\\")\"}"
    );
}

/// A column added to the table: each stored record gains it, its other
/// fields as stored.
#[test]
fn a_stored_array_of_records_keeps_its_values_when_the_row_type_grows() {
    let mut e = older();
    e.execute("ALTER TABLE a ADD COLUMN z int").unwrap();
    let grown = "\"(\\\"2020-01-01 00:00:00.123456\\\",{abcdef},)\"";
    assert_eq!(
        one(&mut e, "SELECT xs FROM ar WHERE k = 1"),
        format!("{{{grown}}}")
    );
}
