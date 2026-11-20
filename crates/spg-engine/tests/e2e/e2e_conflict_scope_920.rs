//! 9.2.0 — `ON CONFLICT … DO UPDATE` sees the target table and `EXCLUDED`
//! together, so an unqualified column in a SET value or the WHERE names
//! both and PostgreSQL 18.6 refuses it (42702); SPG read the target's.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_unqualified_column_in_do_update_is_ambiguous() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TABLE pt (id int PRIMARY KEY, c int, v text)", ""),
        ("INSERT INTO pt VALUES (1, 1, 'a')", ""),
        (
            "INSERT INTO pt VALUES (1, 2, 'b') ON CONFLICT (id) DO UPDATE SET v = v || '+'",
            "ERROR:  42702: column reference \"v\" is ambiguous",
        ),
        (
            "INSERT INTO pt VALUES (1, 2, 'b') ON CONFLICT (id) DO UPDATE SET v = pt.v || '+'",
            "",
        ),
        (
            "INSERT INTO pt VALUES (1, 2, 'b') ON CONFLICT (id) DO UPDATE SET c = c + 1",
            "ERROR:  42702: column reference \"c\" is ambiguous",
        ),
        (
            "INSERT INTO pt VALUES (1, 2, 'b') ON CONFLICT (id) DO UPDATE SET v = excluded.v WHERE v = 'x'",
            "ERROR:  42702: column reference \"v\" is ambiguous",
        ),
        (
            "INSERT INTO pt AS t VALUES (1, 2, 'b') ON CONFLICT (id) DO UPDATE SET v = 'w' WHERE c > 0",
            "ERROR:  42702: column reference \"c\" is ambiguous",
        ),
        // a subquery's own columns are its own
        (
            "INSERT INTO pt VALUES (1, 2, 'b') ON CONFLICT (id) DO UPDATE \
             SET v = (SELECT max(v) FROM pt)",
            "",
        ),
        ("SELECT * FROM pt", "1|1|a+"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
