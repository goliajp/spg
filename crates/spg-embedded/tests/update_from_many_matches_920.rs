//! 9.2.0 — `UPDATE … FROM` and `DELETE … USING` where several source rows
//! match one target row: PostgreSQL 18.6 changes the row once, with one of
//! the matches. SPG raised "more than one row returned by a subquery used
//! as an expression", the lowering having made each source column a scalar
//! subquery. Expected values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn rows(db: &mut Database, sql: &str) -> String {
    let r = db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    r.iter()
        .map(|row| {
            row.iter()
                .map(|v| match v {
                    Value::Int(n) => n.to_string(),
                    other => format!("{other:?}"),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_row_several_source_rows_match_changes_once() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE ta (id int, v int)",
        "CREATE TABLE tb (id int, w int)",
        "INSERT INTO ta VALUES (1, 1), (2, 2)",
        "INSERT INTO tb VALUES (1, 10), (1, 11), (2, 20)",
    ] {
        db.execute(sql).unwrap();
    }
    assert_eq!(
        rows(
            &mut db,
            "UPDATE ta SET v = tb.w FROM tb WHERE tb.id = ta.id RETURNING ta.id, ta.v, tb.w"
        ),
        "1|10|10 2|20|20"
    );
    assert_eq!(
        rows(
            &mut db,
            "DELETE FROM ta USING tb WHERE tb.id = ta.id RETURNING ta.id, tb.w"
        ),
        "1|10 2|20"
    );
    assert_eq!(rows(&mut db, "SELECT count(*)::int FROM ta"), "0");
}
