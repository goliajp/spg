//! 9.2.0 — a whole row read in a query grouped by the row's primary key.
//! PostgreSQL 18.6 lets the key determine every column, the row with
//! them; SPG said column "b" does not exist. A field of a row built from
//! such columns, `(row(b.id, b.y)::fk).y`, said column "y" does not
//! exist. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_primary_key_determines_the_whole_row() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE fk (id int PRIMARY KEY, y text)",
        "INSERT INTO fk VALUES (1, 'p'), (2, 'q')",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT to_json(b), count(*) FROM fk b GROUP BY b.id ORDER BY b.id",
            "{\"id\":1,\"y\":\"p\"}|1\n{\"id\":2,\"y\":\"q\"}|1",
        ),
        (
            "SELECT to_json(fk) FROM fk GROUP BY id ORDER BY id",
            "{\"id\":1,\"y\":\"p\"}\n{\"id\":2,\"y\":\"q\"}",
        ),
        (
            "SELECT (b).y, b.id FROM fk b GROUP BY b.id ORDER BY b.id",
            "p|1\nq|2",
        ),
        (
            "SELECT b FROM fk b GROUP BY b.id ORDER BY b.id",
            "(1,p)\n(2,q)",
        ),
        (
            "SELECT (row(id, y)::fk).y FROM fk b GROUP BY b.id ORDER BY b.id",
            "p\nq",
        ),
        (
            "SELECT b, count(*) FROM fk b GROUP BY b ORDER BY b",
            "(1,p)|1\n(2,q)|1",
        ),
        (
            "SELECT b FROM fk b GROUP BY b.id ORDER BY b DESC",
            "(2,q)\n(1,p)",
        ),
        (
            "SELECT b.id FROM fk b GROUP BY b.id HAVING (b).y = 'q'",
            "2",
        ),
        (
            "SELECT b.id FROM fk b GROUP BY b.id ORDER BY (b).y DESC",
            "2\n1",
        ),
        (
            "SELECT b.id, CASE WHEN (b).y = 'p' THEN to_json(b) END FROM fk b GROUP BY b.id ORDER BY 1",
            "1|{\"id\":1,\"y\":\"p\"}\n2|",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    // an aggregate's own argument stays the row
    assert_eq!(
        run(
            &mut e,
            "SELECT b, count(b), json_agg(b) FROM fk b GROUP BY b.id ORDER BY b.id"
        ),
        "(1,p)|1|[{\"id\":1,\"y\":\"p\"}]\n(2,q)|1|[{\"id\":2,\"y\":\"q\"}]"
    );
    // grouped by another column, the row is not determined
    let got = run(&mut e, "SELECT count(*), to_json(b) FROM fk b GROUP BY b.y");
    assert!(
        got.ends_with(
            "column \"b.*\" must appear in the GROUP BY clause or be used in an aggregate function"
        ),
        "{got}"
    );
}
