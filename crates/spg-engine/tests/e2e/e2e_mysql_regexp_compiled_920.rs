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

/// 9.1.0 answered MySQL's regexp calls as PostgreSQL's, by simple case
/// mapping, so the statements it logged replay to what its server stored
/// (read from the published 9.1.0 image): `regexp_like('Straße','STRASSE')`
/// is 0, and so is a stored generated column over the same match; the
/// compiled filter of `s REGEXP 'STRASSE'` matched only `strasse`, and
/// `regexp_like(s, 'STRASSE')` neither row; `$１` in a replacement was
/// text. (9.1.0 refused a `(?<g>…)` pattern, so no log holds `${g}`.)
/// This release folds case as MySQL does: rewriting the row recomputes 1,
/// and a row 9.1.0 let past a CHECK is refused when it is next updated.
#[test]
fn mysql_regexp_replays_an_older_release_without_unicode_folding() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.replay_as_older_release(true);
    for sql in [
        "CREATE TABLE s (v boolean)",
        "INSERT INTO s SELECT regexp_like('Straße','STRASSE')",
        "CREATE TABLE g (id int, s varchar(20), g boolean AS (s REGEXP 'strasse') STORED)",
        "INSERT INTO g (id, s) VALUES (1, 'Straße')",
        "CREATE TABLE w (s varchar(20))",
        "INSERT INTO w VALUES ('Straße'), ('strasse')",
        "CREATE TABLE k (id int, n int)",
        "INSERT INTO k SELECT 1, count(*) FROM w WHERE s REGEXP 'STRASSE'",
        "INSERT INTO k SELECT 2, count(*) FROM w WHERE regexp_like(s, 'STRASSE')",
        "CREATE TABLE c (id int, s varchar(20), CHECK (s NOT REGEXP 'strasse'))",
        "INSERT INTO c VALUES (1, 'Straße')",
        "CREATE TABLE s2 (v text)",
        "INSERT INTO s2 SELECT regexp_replace('abc','(b)','$１')",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e.replay_as_older_release(false);
    assert_eq!(ids(&mut e, "SELECT v FROM s"), "0");
    assert_eq!(ids(&mut e, "SELECT g FROM g"), "0");
    assert_eq!(ids(&mut e, "SELECT n FROM k ORDER BY id"), "1,0");
    assert_eq!(ids(&mut e, "SELECT v FROM s2"), "a$１c");
    let sql = "SELECT regexp_replace('abc','(b)','$１')";
    assert_eq!(ids(&mut e, sql), "abc");
    e.execute("UPDATE g SET id = 2").unwrap();
    assert_eq!(ids(&mut e, "SELECT g FROM g"), "1");
    assert_eq!(ids(&mut e, "SELECT id FROM c"), "1");
    assert!(e.execute("UPDATE c SET id = 2").is_err());
    assert_eq!(
        ids(&mut e, "SELECT count(*) FROM w WHERE s REGEXP 'STRASSE'"),
        "2"
    );
}

/// A statement keeps the patterns it compiled by pattern text and match
/// type: the same pattern with and without `c`, and on a case-insensitive
/// and a `utf8mb4_bin` column, gets a pattern of its own each, also when
/// twelve patterns rotate through the eight kept and every row replaces
/// entries; three match types per row keep a replaced entry from always
/// having held the same one. The answers are MySQL 9.7.4's.
#[test]
fn mysql_regexp_statement_keeps_each_pattern_by_match_type() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute(
        "CREATE TABLE rk (id INT, a VARCHAR(20), b VARCHAR(20) COLLATE utf8mb4_bin, p VARCHAR(16))",
    )
    .unwrap();
    let patterns = [
        "a", "b+", "c.", "[d]", "e$", "^qq", "g|z", "h?i", "j{1}", "k", "l", "m[a-z]",
    ];
    let subjects = ["qqAbCdEfGhIjKlMn", "qqabcdefghijklmn", "qqABCDEFGHIJKLMN"];
    let values: Vec<String> = (0..24)
        .map(|i| {
            let s = subjects[i % 3];
            format!("({i},'{s}','{s}','{}')", patterns[i % 12])
        })
        .collect();
    e.execute(&format!("INSERT INTO rk VALUES {}", values.join(",")))
        .unwrap();
    let sql = "SELECT id, regexp_instr(a,'B'), regexp_instr(a,'B',1,1,0,'c'), regexp_instr(b,'B'), \
               regexp_instr(b,'B',1,1,0,'i'), regexp_instr(a,p), regexp_instr(b,p), \
               regexp_instr(a,p,1,1,0,'c'), regexp_instr(b,p,1,1,0,'i'), \
               regexp_instr(a,p,1,1,0,'m') FROM rk ORDER BY id";
    let QueryResult::Rows { rows, .. } = e.execute(sql).unwrap() else {
        panic!("{sql}: expected rows");
    };
    let got: Vec<String> = rows
        .iter()
        .map(|r| {
            r.values
                .iter()
                .map(spg_engine::eval::value_to_text)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let want = [
        "0 4 0 0 4 3 0 0 3 3",
        "1 4 0 0 4 4 4 4 4 4",
        "2 4 4 4 4 5 0 0 5 5",
        "3 4 0 0 4 6 6 6 6 6",
        "4 4 0 0 4 0 0 0 0 0",
        "5 4 4 4 4 1 1 1 1 1",
        "6 4 0 0 4 9 0 0 9 9",
        "7 4 0 0 4 10 10 10 10 10",
        "8 4 4 4 4 12 0 0 12 12",
        "9 4 0 0 4 13 0 0 13 13",
        "10 4 0 0 4 14 14 14 14 14",
        "11 4 4 4 4 15 0 0 15 15",
        "12 4 0 0 4 3 0 0 3 3",
        "13 4 0 0 4 4 4 4 4 4",
        "14 4 4 4 4 5 0 0 5 5",
        "15 4 0 0 4 6 6 6 6 6",
        "16 4 0 0 4 0 0 0 0 0",
        "17 4 4 4 4 1 1 1 1 1",
        "18 4 0 0 4 9 0 0 9 9",
        "19 4 0 0 4 10 10 10 10 10",
        "20 4 4 4 4 12 0 0 12 12",
        "21 4 0 0 4 13 0 0 13 13",
        "22 4 0 0 4 14 14 14 14 14",
        "23 4 4 4 4 15 0 0 15 15",
    ];
    assert_eq!(got, want);
}

/// An integer column as regexp_substr's or regexp_replace's string replays
/// as 9.1.0 ran it, read as text, and commits what 9.1.0 committed.
#[test]
fn mysql_regexp_replays_an_older_release_over_an_integer_column() {
    let mut e = mysql();
    e.execute("CREATE TABLE r (id int, s text, p text)")
        .unwrap();
    let sql = "INSERT INTO r SELECT id, regexp_substr(n, '1'), regexp_replace(n, '1', 'x') \
               FROM rc WHERE id < 3";
    e.replay_as_older_release(true);
    e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    e.replay_as_older_release(false);
    assert_eq!(ids(&mut e, "SELECT s FROM r ORDER BY id"), "1,1");
    assert_eq!(ids(&mut e, "SELECT p FROM r ORDER BY id"), "x2,2x");
}
