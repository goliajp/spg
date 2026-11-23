//! 9.2.0 — a parenthesised join on the right of an outer join, `c1 LEFT
//! JOIN (a1 JOIN b1 ON …) ON …`, which SPG refused as not supported. Its
//! relations are read by their own names around it, USING and NATURAL
//! inside it merge as they do unnested, a name two of them show is
//! ambiguous, and a view over it reads back as written. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE c1 (id int, c text)",
        "CREATE TABLE a1 (id int, a text, k int)",
        "CREATE TABLE b1 (id int, b text)",
        "CREATE TABLE d1 (k int, d text)",
        "INSERT INTO c1 VALUES (1, 'c1'), (2, 'c2'), (3, 'c3')",
        "INSERT INTO a1 VALUES (1, 'a1', 10), (2, 'a2', 20), (4, 'a4', 40)",
        "INSERT INTO b1 VALUES (1, 'b1'), (4, 'b4')",
        "INSERT INTO d1 VALUES (10, 'd10'), (40, 'd40')",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn the_relations_inside_read_by_their_own_names() {
    let mut e = engine();
    for (sql, want) in [
        (
            "SELECT * FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id ORDER BY c1.id",
            "1|c1|1|a1|10|1|b1\n2|c2|||||\n3|c3|||||",
        ),
        (
            "SELECT c, a, b FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id ORDER BY 1",
            "c1|a1|b1\nc2||\nc3||",
        ),
        (
            "SELECT a1.*, b1.b FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id ORDER BY c1.id",
            "1|a1|10|b1\n|||\n|||",
        ),
        (
            "SELECT * FROM c1 FULL JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = b1.id ORDER BY 1, 4",
            "1|c1|1|a1|10|1|b1\n2|c2|||||\n3|c3|||||\n||4|a4|40|4|b4",
        ),
        (
            "SELECT c1.id, a1.a, b1.b, d1.d FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id JOIN d1 ON d1.k = a1.k) ON c1.id = a1.id ORDER BY 1",
            "1|a1|b1|d10\n2|||\n3|||",
        ),
        (
            "SELECT c1.id, x.a FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id LEFT JOIN a1 x ON x.id = c1.id ORDER BY 1",
            "1|a1\n2|a2\n3|",
        ),
        (
            "SELECT count(*), count(b1.id) FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id",
            "3|1",
        ),
        (
            "SELECT c1.id, a1.a FROM c1 LEFT JOIN (a1 LEFT JOIN (b1 JOIN d1 ON true) ON a1.id = b1.id) ON c1.id = a1.id ORDER BY 1, 2",
            "1|a1\n1|a1\n2|a2\n3|",
        ),
        (
            "SELECT * FROM c1 JOIN (a1 LEFT JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id ORDER BY 1",
            "1|c1|1|a1|10|1|b1\n2|c2|2|a2|20||",
        ),
        (
            "SELECT * FROM c1 LEFT JOIN (a1 JOIN b1 USING (id)) ON c1.id = a1.id ORDER BY 1",
            "1|c1|1|a1|10|b1\n2|c2||||\n3|c3||||",
        ),
        (
            "SELECT a1.id, b1.id, a1.* FROM c1 LEFT JOIN (a1 LEFT JOIN b1 USING (id)) ON c1.id = a1.id ORDER BY 1",
            "1|1|1|a1|10\n2||2|a2|20\n||||",
        ),
        (
            "SELECT * FROM c1 LEFT JOIN (a1 NATURAL JOIN b1) ON c1.id = b1.id ORDER BY 1",
            "1|c1|1|a1|10|b1\n2|c2||||\n3|c3||||",
        ),
        (
            "SELECT k FROM c1 LEFT JOIN (a1 JOIN d1 ON a1.k = d1.k) ON c1.id = a1.id",
            "ERROR: column reference \"k\" is ambiguous",
        ),
        (
            "SELECT c1.id, id FROM c1 LEFT JOIN (a1 JOIN b1 USING (id)) ON c1.id = a1.id",
            "ERROR: column reference \"id\" is ambiguous",
        ),
    ] {
        let got = run(&mut e, sql);
        assert!(
            got == want || got.ends_with(want.trim_start_matches("ERROR: ")),
            "{sql}\n{got}"
        );
    }
}

#[test]
fn views_prepared_statements_and_writes_read_it_too() {
    let mut e = engine();
    e.execute(
        "CREATE VIEW vnj AS SELECT c1.id, a1.a, b1.b \
         FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id",
    )
    .unwrap();
    assert_eq!(
        run(&mut e, "SELECT pg_get_viewdef('vnj'::regclass)"),
        " SELECT c1.id,\n    a1.a,\n    b1.b\n   FROM (c1\n     LEFT JOIN (a1\n     \
         JOIN b1 ON ((a1.id = b1.id))) ON ((c1.id = a1.id)));"
    );
    assert_eq!(
        run(&mut e, "SELECT * FROM vnj ORDER BY 1"),
        "1|a1|b1\n2||\n3||"
    );
    e.execute(
        "PREPARE pnj(int) AS SELECT c1.id, b1.b \
         FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) ON c1.id = a1.id WHERE c1.id = $1",
    )
    .unwrap();
    assert_eq!(run(&mut e, "EXECUTE pnj(1)"), "1|b1");
    assert_eq!(run(&mut e, "EXECUTE pnj(2)"), "2|");
    e.execute("CREATE TABLE t2 (id int, b text)").unwrap();
    e.execute("INSERT INTO t2 VALUES (1, 'x'), (2, 'x'), (3, 'x')")
        .unwrap();
    e.execute(
        "UPDATE t2 SET b = 'u' FROM c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) \
         ON c1.id = a1.id WHERE t2.id = c1.id AND b1.id IS NOT NULL",
    )
    .unwrap();
    e.execute(
        "DELETE FROM t2 USING c1 LEFT JOIN (a1 JOIN b1 ON a1.id = b1.id) \
         ON c1.id = a1.id WHERE t2.id = c1.id AND b1.id IS NULL",
    )
    .unwrap();
    assert_eq!(run(&mut e, "SELECT * FROM t2 ORDER BY 1"), "1|u");
}

/// A view's `*` over the join, and `a1.*`: each column under its relation,
/// the one USING merged under the side it is read from.
#[test]
fn a_views_star_names_each_column_by_its_relation() {
    let mut e = engine();
    e.execute("CREATE TABLE c2 (cid int, c text)").unwrap();
    e.execute("INSERT INTO c2 VALUES (1, 'c1'), (2, 'c2'), (3, 'c3')")
        .unwrap();
    e.execute(
        "CREATE VIEW vs AS SELECT * FROM c2 LEFT JOIN (a1 JOIN b1 USING (id)) ON c2.cid = a1.id",
    )
    .unwrap();
    e.execute(
        "CREATE VIEW vq AS SELECT c2.cid, a1.* FROM c2 LEFT JOIN (a1 JOIN b1 USING (id)) \
         ON c2.cid = a1.id",
    )
    .unwrap();
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('vs'::regclass)",
            " SELECT c2.cid,\n    c2.c,\n    a1.id,\n    a1.a,\n    a1.k,\n    b1.b\n   FROM (c2\n     LEFT JOIN (a1\n     JOIN b1 USING (id)) ON ((c2.cid = a1.id)));",
        ),
        (
            "SELECT * FROM vs ORDER BY 1",
            "1|c1|1|a1|10|b1\n2|c2||||\n3|c3||||",
        ),
        (
            "SELECT pg_get_viewdef('vq'::regclass)",
            " SELECT c2.cid,\n    a1.id,\n    a1.a,\n    a1.k\n   FROM (c2\n     LEFT JOIN (a1\n     JOIN b1 USING (id)) ON ((c2.cid = a1.id)));",
        ),
        (
            "SELECT * FROM c2 LEFT JOIN (a1 RIGHT JOIN b1 USING (id)) ON c2.cid = b1.id ORDER BY 1",
            "1|c1|1|a1|10|b1\n2|c2||||\n3|c3||||",
        ),
        (
            "SELECT * FROM c2 LEFT JOIN (a1 FULL JOIN b1 USING (id)) ON c2.cid = a1.id ORDER BY 1",
            "1|c1|1|a1|10|b1\n2|c2|2|a2|20|\n3|c3||||",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
