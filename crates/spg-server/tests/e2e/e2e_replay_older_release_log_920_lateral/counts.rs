//! Row counts 9.1.0 evaluated, or left, by the kind of statement they were in.

use super::replays_to;

/// 9.1.0 evaluated each row count when an INSERT, UPDATE, DELETE or `DO`
/// block's SELECT started, `LIMIT` before `OFFSET`, and refused one that read
/// an outer column. It left alone those of a CREATE TABLE AS (c1 to c7), a
/// materialized view (m1, and its REFRESH), a view's body (V1, V2), and a
/// query in a function (F1), whose `LIMIT` or `OFFSET` then limited nothing;
/// a count the parser had folded (c6) still did:
///
/// ```text
///   c1, c7, m1, V1, F1, S1, R1  LATERAL (SELECT a FROM p ORDER BY a LIMIT t.n)
///   c2, V2  LATERAL (… LIMIT n)           c5  LATERAL (… LIMIT (SELECT 1))
///   c3  LATERAL (… OFFSET t.n)            c6  LIMIT 1 + 1
///   c4  (… WHERE p.a = t.n LIMIT t.n)
///   B1  LATERAL (… LIMIT t.n OFFSET n)    B2  LATERAL (… LIMIT n OFFSET t.n)
///   D1  DISTINCT ON ((… LIMIT t.n - t.n + 1)), G1  generate_series(1, (… same))
///   W1  (WITH c … LIMIT same)             U1  UPDATE … SET, X1  DELETE … WHERE EXISTS
/// ```
#[test]
fn count_kinds_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-count-kinds",
        &[
            (
                r#"SELECT * FROM c1 ORDER BY 1, 2"#,
                r#"
a,1
a,2
a,3
b,1
b,2
b,3
"#,
            ),
            (
                r#"SELECT * FROM c2 ORDER BY 1, 2"#,
                r#"
a,1
a,2
a,3
b,1
b,2
b,3
"#,
            ),
            (
                r#"SELECT * FROM c3 ORDER BY 1, 2"#,
                r#"
a,1
a,2
a,3
b,1
b,2
b,3
"#,
            ),
            (
                r#"SELECT * FROM c4 ORDER BY 1, 2"#,
                r#"
a,1
b,2
"#,
            ),
            (
                r#"SELECT * FROM c5 ORDER BY 1, 2"#,
                r#"
a,1
a,2
a,3
b,1
b,2
b,3
"#,
            ),
            (
                r#"SELECT a FROM c6 ORDER BY a"#,
                r#"
1
2
"#,
            ),
            (
                r#"SELECT * FROM c7 ORDER BY 1, 2"#,
                r#"
a,1
a,2
a,3
b,1
b,2
b,3
c,1
c,2
c,3
"#,
            ),
            (
                r#"SELECT * FROM m1 ORDER BY 1, 2"#,
                r#"
a,1
a,2
a,3
b,1
b,2
b,3
c,1
c,2
c,3
"#,
            ),
            (
                r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a COLLATE "C""#,
                r#"
B1 both,refused,42P01
B2 both,refused,42000
D1 distinct on,refused,42P01
F1 function,k,9
G1 call argument,refused,42883
R1 for loop,refused,42P01
S1 select into,refused,42P01
U1 update,refused,42P01
V1 view,a,1
V1 view,a,2
V1 view,a,3
V1 view,b,1
V1 view,b,2
V1 view,b,3
V1 view,c,1
V1 view,c,2
V1 view,c,3
V2 view bare,a,1
V2 view bare,a,2
V2 view bare,a,3
V2 view bare,b,1
V2 view bare,b,2
V2 view bare,b,3
V2 view bare,c,1
V2 view bare,c,2
V2 view bare,c,3
W1 own with,refused,42P01
X1 delete,refused,42P01
"#,
            ),
            (
                r#"SELECT * FROM t ORDER BY x"#,
                r#"
a,1
b,2
c,1
"#,
            ),
            (
                r#"SELECT a FROM p ORDER BY a"#,
                r#"
1
2
3
"#,
            ),
        ],
    );
}

/// 9.1.0 ran the sequence calls in a statement's VALUES, and one naming its
/// sequence by an expression, before the statement's row counts, whether or
/// not the database had a function. It refused a count past 32 bits (B1):
///
/// ```text
///   N1, F1  VALUES (…, setval('s', 3), (… LIMIT (SELECT last_value FROM s)))
///   F2, F3  the same with nextval('s3')   B1  INSERT … LIMIT (SELECT 5000000000)
///   sr      UPDATE … SET v = setval(pg_get_serial_sequence('sr', 'id'), 4), n = (… same)
/// ```
#[test]
fn count_order_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-count-order",
        &[
            (
                r#"SELECT how, v, n FROM r ORDER BY how COLLATE "C", v, n"#,
                r#"
B1 big 42000,0,0
F1 setval,3,3
F2 nextval,1,1
F3 nextval,2,2
N1 no function,3,3
"#,
            ),
            (
                r#"SELECT id, v, n FROM sr"#,
                r#"
1,4,4
"#,
            ),
            (
                r#"SELECT x FROM lg ORDER BY x"#,
                r#"
"#,
            ),
            (
                r#"SELECT last_value FROM s2"#,
                r#"
3
"#,
            ),
            (
                r#"SELECT last_value FROM s3"#,
                r#"
2
"#,
            ),
            (
                r#"SELECT last_value FROM sr_id_seq"#,
                r#"
4
"#,
            ),
        ],
    );
}

/// `UPDATE t SET o = lo_create(0)` over three rows: 9.1.0 made one large
/// object and gave each row its oid. `VALUES` made one for each call.
#[test]
fn large_object_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-large-object-per-statement",
        &[
            (
                r#"SELECT count(DISTINCT o), count(*) FROM t"#,
                r#"
1,3
"#,
            ),
            (
                r#"SELECT count(DISTINCT o), count(*) FROM v"#,
                r#"
2,2
"#,
            ),
            (
                r#"SELECT count(*) FROM pg_largeobject_metadata"#,
                r#"
3
"#,
            ),
        ],
    );
}
