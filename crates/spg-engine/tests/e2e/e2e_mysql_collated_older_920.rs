//! A MySQL statement a release before 9.2.0 logged replays to what that
//! release stored: INSTR, LOCATE and POSITION compared by the collation of
//! both strings, so `instr('Bb', 'b' COLLATE utf8mb4_bin)` and
//! `instr('Bb', BINARY 'b')` stored 2, where this release, as MySQL 9.7
//! does, searches by the string searched alone and answers 1. JSON_QUOTE
//! quoted a binary string, which this release refuses as MySQL does.

use spg_engine::{Engine, QueryResult};

fn texts(e: &mut Engine, sql: &str) -> String {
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

const SEARCHES: [&str; 4] = [
    "INSERT INTO s SELECT 1, instr('Bb', 'b' COLLATE utf8mb4_bin)",
    "INSERT INTO s SELECT 2, instr('Bb', BINARY 'b')",
    "INSERT INTO s SELECT 3, locate('b' COLLATE utf8mb4_bin, 'Bb')",
    "INSERT INTO s SELECT 4, position(BINARY 'b' IN 'Bb')",
];

#[test]
fn mysql_search_replays_an_older_release_by_both_collations() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE s (id int, v int)").unwrap();
    e.replay_as_older_release(true);
    for sql in SEARCHES {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e.replay_as_older_release(false);
    assert_eq!(texts(&mut e, "SELECT v FROM s ORDER BY id"), "2,2,2,2");
    e.execute("DELETE FROM s").unwrap();
    for sql in SEARCHES {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(texts(&mut e, "SELECT v FROM s ORDER BY id"), "1,1,1,1");
}

#[test]
fn mysql_json_quote_replays_an_older_release_quoting_a_binary_string() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE q (v text)").unwrap();
    let sql = "INSERT INTO q SELECT json_quote(_binary 'a')";
    e.replay_as_older_release(true);
    e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    e.replay_as_older_release(false);
    assert_eq!(texts(&mut e, "SELECT v FROM q"), "\"a\"");
    let err = e.execute(sql).unwrap_err().to_string();
    assert!(err.contains("CHARACTER SET 'binary'"), "{err}");
    assert_eq!(texts(&mut e, "SELECT count(*) FROM q"), "1");
}
