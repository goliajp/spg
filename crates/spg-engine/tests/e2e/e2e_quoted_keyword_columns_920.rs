//! 9.2.0 — a quoted `"case"` or `"exists"` in an expression is a column of
//! that name, as PostgreSQL 18.6 reads any quoted identifier. SPG read them
//! as the keywords and failed with a syntax error. Expected values are
//! PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_quoted_keyword_is_a_column() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"SELECT "case" FROM (SELECT 1 "case") s"#, "1"),
        (
            r#"SELECT "case" + 1, s."case" FROM (SELECT 1 "case") s"#,
            "2|1",
        ),
        (r#"SELECT "exists" FROM (SELECT 1 "exists") s"#, "1"),
        (
            r#"SELECT "case""#,
            r#"ERROR:  42703: column "case" does not exist"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
