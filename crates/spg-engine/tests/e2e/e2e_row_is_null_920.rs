//! 9.2.0 — `t IS [NOT] NULL` on a whole row in WHERE tests its fields, as
//! PostgreSQL 18.6 does and as SPG already did in a select list: NULL when
//! every field is, NOT NULL when none is. A WHERE runs compiled, and the
//! compiled test asked only whether the row itself was NULL, so 9.1.0
//! counted none of `u` IS NULL and every row IS NOT NULL. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_whole_row_in_where_is_null_by_its_fields() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE u (a int, b int)",
        "INSERT INTO u VALUES (1, 1), (NULL, NULL), (1, NULL)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        ("SELECT count(*) FROM u WHERE u IS NULL", "1"),
        ("SELECT count(*) FROM u WHERE u IS NOT NULL", "1"),
        ("SELECT count(*) FROM u x WHERE x IS NULL", "1"),
        ("SELECT count(*) FROM u WHERE u.* IS NOT NULL", "1"),
        ("SELECT count(*) FROM u WHERE (u.*) IS NULL", "1"),
        ("SELECT count(*) FROM u WHERE NOT (u IS NULL)", "2"),
        ("SELECT a, b FROM u WHERE u IS NOT NULL", "1|1"),
        ("SELECT count(*) FROM u WHERE row(a, b) IS NULL", "1"),
        // a select list said so already
        (
            "SELECT u IS NULL, u IS NOT NULL FROM u ORDER BY a, b",
            "f|t\nf|f\nt|f",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
