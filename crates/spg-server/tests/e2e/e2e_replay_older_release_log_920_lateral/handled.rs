//! LATERAL bodies 9.1.0 refused, and the handlers that ran for them.

use super::replays_to;

/// `LIMIT t.n` in a LATERAL body was refused, and a `DO` block's handler ran.
#[test]
fn refused_limit_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-refused-limit",
        &[
            (
                r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a"#,
                r#"
refused,42P01,NULL
"#,
            ),
            (
                r#"SELECT n FROM last"#,
                r#"
1
"#,
            ),
        ],
    );
}

/// Each body in a `DO` block whose handler stores the SQLSTATE:
///
/// ```text
///   H1  SELECT a FROM p WHERE p.a = t.n AND n > 0
///   H2  SELECT a FROM p WHERE p.a >= t.n ORDER BY a LIMIT t.n
///   H3  SELECT t.*
///   H4  SELECT string_agg(… ORDER BY r.k) FILTER (WHERE r.m = t.n) AS s FROM r
///   H5  SELECT n + 1 AS j
///   H6  SELECT p.a + n AS j FROM p WHERE p.a = t.n
///   H7  SELECT p.a + t.n AS j FROM p WHERE p.a = t.n
/// ```
#[test]
fn handled_refusals_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-handled-refusals",
        &[
            (
                r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a COLLATE "C""#,
                r#"
H1 bare,refused,42703
H2 limit,refused,42P01
H3 star,refused,42P01
H4 filter,refused,42P01
H5 nofrom bare,a,2
H5 nofrom bare,b,3
H6 item bare,refused,42703
H7 qualified,a,2
H7 qualified,b,4
"#,
            ),
            (
                r#"SELECT n FROM last"#,
                r#"
1
"#,
            ),
        ],
    );
}

/// Bodies with a WITH clause or a subquery, each in a `DO` block with a handler.
#[test]
fn nested_bodies_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-nested-bodies",
        &[(
            r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a COLLATE "C""#,
            r#"
W1 inner,refused,42P01
W2 outer in with,refused,42P01
W3 scalar sub,refused,42883
W4 exists sub,refused,42P01
W5 uncorrelated with,refused,42P01
"#,
        )],
    );
}

/// A body with a WITH clause or a subquery over no left row: text columns.
#[test]
fn probe_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-probe",
        &[
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name IN ('c5', 'c6') ORDER BY 1, ordinal_position"#,
                r#"
c5,y,text
c5,k,text
c6,y,text
c6,k,text
"#,
            ),
            (
                r#"SELECT * FROM c5"#,
                r#"
later,abc
"#,
            ),
            (
                r#"SELECT * FROM c6"#,
                r#"
later,abc
"#,
            ),
        ],
    );
}

/// A row count that reads the left row, or a row around a subquery, each in a
/// `DO` block whose handler stores the SQLSTATE:
///
/// ```text
///   L1  LATERAL (… LIMIT n)                 L5  EXISTS (… LIMIT t.n)
///   L2  LATERAL (… OFFSET t.n)              L6  t.n IN (… LIMIT t.n)
///   L3  LATERAL (… p.a >= t.n … OFFSET n)   L7  LATERAL (… LIMIT (SELECT 1))
///   L4  (… LIMIT t.n - t.n + 1)             L8  LATERAL (… UNION ALL (… LIMIT t.n))
/// ```
#[test]
fn row_counts_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-row-counts",
        &[(
            r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a COLLATE "C""#,
            r#"
L1 bare limit,refused,42000
L2 offset,refused,42P01
L3 bare offset where,refused,42000
L4 scalar,refused,42P01
L5 exists,refused,42P01
L6 in,refused,42P01
L7 const sub,a,1
L7 const sub,b,2
L8 arm,refused,42P01
"#,
        )],
    );
}
