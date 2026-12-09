//! 9.2.0 — `ROWS FROM (…)` beside another FROM item: after a comma, on
//! either side of a JOIN, as a LATERAL item, with column aliases and WITH
//! ORDINALITY, and in an UPDATE's FROM or a DELETE's USING list, a rule's
//! among them. SPG refused each with relation "r" does not exist (42P01);
//! a stored table of the alias's name was read in its place. A view over
//! such a list keeps it in its text with `*` expanded. Expected answers are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const STEPS: &[(&str, &str)] = &[
    (
        "CREATE TABLE c (id int, n int); INSERT INTO c VALUES (2, 1007), (3, 1), (5, 50)",
        "C CREATE TABLE\nC INSERT 0 3",
    ),
    (
        "SELECT r.g, c.n FROM ROWS FROM (generate_series(2, 3)) AS r(g), c \
         WHERE c.id = r.g ORDER BY 1",
        "T g:23 n:23\nD 2|1007\nD 3|1\nC SELECT 2",
    ),
    (
        "SELECT r.g, c.n FROM c, ROWS FROM (generate_series(2, 3)) AS r(g) \
         WHERE c.id = r.g ORDER BY 1",
        "T g:23 n:23\nD 2|1007\nD 3|1\nC SELECT 2",
    ),
    (
        "SELECT r.g, c.n FROM ROWS FROM (generate_series(2, 3)) AS r(g) \
         JOIN c ON c.id = r.g ORDER BY 1",
        "T g:23 n:23\nD 2|1007\nD 3|1\nC SELECT 2",
    ),
    (
        "SELECT r.g, c.n FROM c JOIN ROWS FROM (generate_series(2, 3)) AS r(g) \
         ON c.id = r.g ORDER BY 1",
        "T g:23 n:23\nD 2|1007\nD 3|1\nC SELECT 2",
    ),
    (
        "SELECT g FROM ROWS FROM (generate_series(2, 3)) AS r(g), c WHERE c.id = g ORDER BY 1",
        "T g:23\nD 2\nD 3\nC SELECT 2",
    ),
    (
        "SELECT r.g, r.h, c.n FROM ROWS FROM (generate_series(2, 3), generate_series(5, 7)) \
         AS r(g, h), c WHERE c.id = r.g OR c.id = r.h ORDER BY 1, 2, 3",
        "T g:23 h:23 n:23\nD 2|5|50\nD 2|5|1007\nD 3|6|1\nC SELECT 3",
    ),
    (
        "SELECT * FROM ROWS FROM (generate_series(2, 3), generate_series(5, 7)) \
         WITH ORDINALITY AS r(g, h, o) JOIN c ON c.id = r.h ORDER BY o",
        "T g:23 h:23 o:20 id:23 n:23\nD 2|5|1|5|50\nC SELECT 1",
    ),
    (
        "SELECT * FROM c LEFT JOIN ROWS FROM (generate_series(2, 3), generate_series(5, 7)) \
         WITH ORDINALITY AS r(g, h, o) ON c.id = r.g ORDER BY c.id",
        "T id:23 n:23 g:23 h:23 o:20\nD 2|1007|2|5|1\nD 3|1|3|6|2\nD 5|50|NULL|NULL|NULL\n\
         C SELECT 3",
    ),
    (
        "SELECT * FROM ROWS FROM (generate_series(1, 2), generate_series(10, 12)) \
         WITH ORDINALITY AS r RIGHT JOIN c ON c.id = r.ordinality ORDER BY c.id",
        "T generate_series:23 generate_series:23 ordinality:20 id:23 n:23\n\
         D 2|11|2|2|1007\nD NULL|12|3|3|1\nD NULL|NULL|NULL|5|50\nC SELECT 3",
    ),
    (
        "SELECT * FROM ROWS FROM (generate_series(1, 2), generate_series(10, 12)), c \
         ORDER BY 1, 2, 3",
        "T generate_series:23 generate_series:23 id:23 n:23\n\
         D 1|10|2|1007\nD 1|10|3|1\nD 1|10|5|50\nD 2|11|2|1007\nD 2|11|3|1\nD 2|11|5|50\n\
         D NULL|12|2|1007\nD NULL|12|3|1\nD NULL|12|5|50\nC SELECT 9",
    ),
    (
        "SELECT c.id, r.* FROM c, LATERAL ROWS FROM (generate_series(1, c.id), \
         generate_series(c.id, c.id + 1)) AS r(a, b) WHERE c.id < 4 ORDER BY 1, 2, 3",
        "T id:23 a:23 b:23\nD 2|1|2\nD 2|2|3\nD 3|1|3\nD 3|2|4\nD 3|3|NULL\nC SELECT 5",
    ),
    (
        "SELECT * FROM ROWS FROM (generate_series(1, 2)) AS a(x), \
         ROWS FROM (generate_series(1, 3), unnest(ARRAY['p','q'])) AS b(y, z) \
         WHERE a.x = b.y ORDER BY 1",
        "T x:23 y:23 z:25\nD 1|1|p\nD 2|2|q\nC SELECT 2",
    ),
    // a stored table of the alias's name is not what the item reads
    (
        "CREATE TABLE r (g int, zz int); INSERT INTO r VALUES (99, 99)",
        "C CREATE TABLE\nC INSERT 0 1",
    ),
    (
        "SELECT r.g FROM ROWS FROM (generate_series(2, 3)) AS r(g), c WHERE c.id = r.g ORDER BY 1",
        "T g:23\nD 2\nD 3\nC SELECT 2",
    ),
    (
        "SELECT g FROM ROWS FROM (generate_series(2, 3)) AS r(g), c WHERE c.id = g ORDER BY 1",
        "T g:23\nD 2\nD 3\nC SELECT 2",
    ),
    (
        "CREATE VIEW v AS SELECT r.g, c.n FROM ROWS FROM (generate_series(2, 3)) AS r(g), c \
         WHERE c.id = r.g",
        "C CREATE VIEW",
    ),
    (
        "SELECT * FROM v ORDER BY 1",
        "T g:23 n:23\nD 2|1007\nD 3|1\nC SELECT 2",
    ),
    (
        "UPDATE c SET n = n + r.g FROM ROWS FROM (generate_series(2, 3)) AS r(g), \
         (SELECT 5 AS x) q WHERE c.id = r.g",
        "C UPDATE 2",
    ),
    (
        "DELETE FROM c USING ROWS FROM (generate_series(5, 6)) AS r(g), (SELECT 1) q \
         WHERE c.id = r.g",
        "C DELETE 1",
    ),
    (
        "SELECT * FROM c ORDER BY id",
        "T id:23 n:23\nD 2|1009\nD 3|4\nC SELECT 2",
    ),
];

/// A rule whose UPDATE or DELETE lists ROWS FROM beside a subquery reading
/// NEW: each target row is changed once, by the first rule row reaching it.
const RULES: &[(&str, &str)] = &[
    (
        "CREATE TABLE k (id int, n int); INSERT INTO k VALUES (2, 1007), (3, 1); \
         CREATE TABLE e6 (v int); CREATE TABLE e8 (v int); CREATE TABLE e9 (v int)",
        "C CREATE TABLE\nC INSERT 0 2\nC CREATE TABLE\nC CREATE TABLE\nC CREATE TABLE",
    ),
    (
        "CREATE RULE s6 AS ON INSERT TO e6 DO ALSO UPDATE k SET n = n + q.x + r.g \
         FROM ROWS FROM (generate_series(2, 3)) AS r(g), (SELECT new.v AS x) q \
         WHERE k.id = r.g",
        "C CREATE RULE",
    ),
    ("INSERT INTO e6 VALUES (10), (20)", "C INSERT 0 2"),
    (
        "SELECT * FROM k ORDER BY id",
        "T id:23 n:23\nD 2|1019\nD 3|14\nC SELECT 2",
    ),
    (
        "CREATE RULE s8 AS ON INSERT TO e8 DO ALSO DELETE FROM k \
         USING (SELECT new.v AS x) q, ROWS FROM (generate_series(2, 2)) AS r(g) \
         WHERE k.id = r.g AND q.x = 1",
        "C CREATE RULE",
    ),
    ("INSERT INTO e8 VALUES (1)", "C INSERT 0 1"),
    (
        "SELECT * FROM k ORDER BY id",
        "T id:23 n:23\nD 3|14\nC SELECT 1",
    ),
    (
        "CREATE RULE s9 AS ON INSERT TO e9 DO ALSO UPDATE k SET n = r.g + new.v \
         FROM ROWS FROM (generate_series(3, 3)) WITH ORDINALITY AS r(g, o) \
         JOIN (SELECT 1 AS k) j ON j.k = r.o WHERE k.id = r.g",
        "C CREATE RULE",
    ),
    ("INSERT INTO e9 VALUES (40)", "C INSERT 0 1"),
    (
        "SELECT * FROM k ORDER BY id",
        "T id:23 n:23\nD 3|43\nC SELECT 1",
    ),
];

#[test]
fn rows_from_beside_another_from_item() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in STEPS {
        assert_eq!(simple(&mut s, sql), *want, "{sql}");
    }
    for sql in [
        "CREATE VIEW v2 AS SELECT * FROM c LEFT JOIN ROWS FROM (generate_series(2, 3), \
         generate_series(5, 7)) WITH ORDINALITY AS r(g, h, o) ON c.id = r.g",
        "CREATE VIEW v3 AS SELECT * FROM ROWS FROM (generate_series(1, 2), \
         unnest(ARRAY['p','q'])) AS b(y, z) JOIN c ON c.id = b.y",
    ] {
        assert_eq!(simple(&mut s, sql), "C CREATE VIEW", "{sql}");
    }
    for (view, want) in [
        (
            "v",
            " SELECT r.g,\n    c.n\n   FROM generate_series(2, 3) r(g),\n    c\n  \
             WHERE (c.id = r.g);",
        ),
        (
            "v2",
            " SELECT c.id,\n    c.n,\n    r.g,\n    r.h,\n    r.o\n   FROM (c\n     \
             LEFT JOIN ROWS FROM(generate_series(2, 3), generate_series(5, 7)) \
             WITH ORDINALITY r(g, h, o) ON ((c.id = r.g)));",
        ),
        (
            "v3",
            " SELECT b.y,\n    b.z,\n    c.id,\n    c.n\n   FROM (ROWS FROM(generate_series(1, 2), \
             unnest(ARRAY['p'::text, 'q'::text])) b(y, z)\n     JOIN c ON ((c.id = b.y)));",
        ),
    ] {
        let sql = format!("SELECT pg_get_viewdef('{view}')");
        assert_eq!(one(&mut s, &sql), want, "{view}");
    }
    assert_eq!(
        simple(&mut s, "SELECT * FROM v3 ORDER BY id"),
        "T y:23 z:25 id:23 n:23\nD 2|q|2|1009\nC SELECT 1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_rule_lists_rows_from_beside_a_subquery() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in RULES {
        assert_eq!(simple(&mut s, sql), *want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
