//! 9.2.0 — a RANGE frame with an offset over an ORDER BY key holding NULLs:
//! NULLs are peers of each other alone, so a NULL row's frame is the NULLs
//! and no other row's frame holds one. SPG refused the frame as "not
//! supported for column type integer" once a NULL reached it. Expected
//! values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_range_offset_frame_takes_nulls_as_their_own_peers() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE wr (g int, x int, d date)")
        .unwrap();
    db.execute(
        "INSERT INTO wr VALUES (1, 1, '2024-01-01'), (1, 2, '2024-01-02'), (1, null, null), \
         (2, 5, '2024-01-05'), (2, 5, '2024-01-05'), (3, null, null)",
    )
    .unwrap();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT string_agg(coalesce(x::text,'N') || ':' || coalesce(s::text,'N') || ':' || c, ' ' \
             ORDER BY x NULLS LAST, g) FROM (SELECT g, x, sum(x) OVER (ORDER BY x RANGE BETWEEN 1 \
             PRECEDING AND 1 FOLLOWING) s, count(*) OVER (ORDER BY x GROUPS BETWEEN 1 PRECEDING AND \
             CURRENT ROW) c FROM wr) z",
            "1:3:1 2:3:2 5:10:3 5:10:3 N:N:4 N:N:4",
        ),
        (
            "SELECT string_agg(coalesce(d::text,'N') || ':' || c, ' ' ORDER BY d NULLS LAST, g) FROM \
             (SELECT g, d, count(*) OVER (ORDER BY d RANGE BETWEEN interval '1 day' PRECEDING AND \
             CURRENT ROW) c FROM wr) z",
            "2024-01-01:1 2024-01-02:2 2024-01-05:2 2024-01-05:2 N:2 N:2",
        ),
        (
            "SELECT string_agg(coalesce(x::text,'N') || ':' || coalesce(s::text,'N'), ' ' ORDER BY x \
             DESC NULLS FIRST, g) FROM (SELECT g, x, sum(x) OVER (ORDER BY x DESC NULLS FIRST RANGE \
             BETWEEN 1 PRECEDING AND CURRENT ROW) s FROM wr) z",
            "N:N N:N 5:10 5:10 2:2 1:3",
        ),
    ] {
        let got = db.query(sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
