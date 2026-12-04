//! 9.2.0 — MySQL's `regexp_like` over a literal pattern is compiled once for
//! the statement, its case decided by the operands' collation before any
//! row, and answers what the call per row answers. A statement a release
//! before 9.2.0 logged replays `REGEXP` as that release ran it: ignoring
//! case whatever the collation, so a committed delete removes the same rows.

use spg_engine::{Engine, QueryResult};

fn mysql() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute(
        "CREATE TABLE rc (id INT, a VARCHAR(10), b VARCHAR(10) COLLATE utf8mb4_bin, \
         c CHAR(4), n INT)",
    )
    .unwrap();
    e.execute(
        "INSERT INTO rc VALUES (1,'abc','abc','ab',12),(2,'ABC','ABC','AB',21),\
         (3,'a\\nb','a\\nb',NULL,NULL),(4,'xyz','xyz','x',3)",
    )
    .unwrap();
    e
}

fn ids(e: &mut Engine, sql: &str) -> String {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("{sql}: expected rows");
    };
    rows.iter()
        .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
        .collect::<Vec<_>>()
        .join(",")
}

/// The compiled step (a literal pattern) and the call per row (the same
/// pattern built by `concat`) agree on case, match type, lines, a CHAR and
/// an integer operand.
#[test]
fn mysql_regexp_compiled_matches_the_call_per_row() {
    let mut e = mysql();
    for (subject, pattern, flags, want) in [
        ("a", "B", None, "1,2,3"),
        ("b", "B", None, "2"),
        ("b", "B", Some("i"), "1,2,3"),
        ("a", "B", Some("c"), "2"),
        ("a", "a.b", None, ""),
        ("a", "a.b", Some("n"), "3"),
        ("a", "^b$", Some("m"), "3"),
        ("c", "b$", None, "1,2"),
        ("n", "^1", None, "1"),
        ("a", "^[a-c]+$", None, "1,2"),
    ] {
        let flags = flags.map_or(String::new(), |f| format!(", '{f}'"));
        for p in [format!("'{pattern}'"), format!("concat('', '{pattern}')")] {
            let sql =
                format!("SELECT id FROM rc WHERE regexp_like({subject}, {p}{flags}) ORDER BY id");
            assert_eq!(ids(&mut e, &sql), want, "{sql}");
        }
    }
    for (sql, want) in [
        ("SELECT id FROM rc WHERE a REGEXP 'B' ORDER BY id", "1,2,3"),
        ("SELECT id FROM rc WHERE b RLIKE 'B' ORDER BY id", "2"),
        ("SELECT id FROM rc WHERE a NOT REGEXP 'B' ORDER BY id", "4"),
    ] {
        assert_eq!(ids(&mut e, sql), want, "{sql}");
    }
}

/// An older release lowered `b REGEXP 'B'` to `regexp_like(b, 'B', 'i')`:
/// the delete it committed on a `utf8mb4_bin` column removed `abc` too.
#[test]
fn mysql_regexp_replays_an_older_release_ignoring_case() {
    let mut e = mysql();
    e.replay_as_older_release(true);
    e.execute("DELETE FROM rc WHERE b REGEXP 'B'").unwrap();
    e.replay_as_older_release(false);
    assert_eq!(ids(&mut e, "SELECT id FROM rc ORDER BY id"), "4");

    let mut e = mysql();
    e.execute("DELETE FROM rc WHERE b REGEXP 'B'").unwrap();
    assert_eq!(ids(&mut e, "SELECT id FROM rc ORDER BY id"), "1,3,4");
    let sql = "SELECT id FROM rc WHERE b REGEXP 'B' ORDER BY id";
    assert_eq!(ids(&mut e, sql), "");
    e.replay_as_older_release(true);
    assert_eq!(ids(&mut e, sql), "1,3");
    e.replay_as_older_release(false);
    assert_eq!(ids(&mut e, sql), "");
    // one text prepared both ways: the older reading is not answered from
    // the plan cache the newer one filled, nor the other way round
    let newer = e.prepare_cached(sql).unwrap();
    e.replay_as_older_release(true);
    let older = e.prepare_cached(sql).unwrap();
    e.replay_as_older_release(false);
    assert_ne!(older, newer, "{sql}: the older reading came from the cache");
    assert_eq!(e.prepare_cached(sql).unwrap(), newer, "{sql}");
}
