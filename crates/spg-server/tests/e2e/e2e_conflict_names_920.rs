//! The names an ON CONFLICT target writes through the table's alias or
//! another qualifier, where a target's missing column is reported with
//! bound parameters, and a sign on an untyped parameter under EXPLAIN or
//! in MERGE, as PostgreSQL 18.6 answers them.

use crate::e2e_error_position_gaps_920::{Case, differences};

const SYNTAX: &str = "syntax error at or near \")\"";
const NOPE: &str = "column \"nope\" does not exist";
const AMBIGUOUS: &str = "operator is not unique: - unknown";

/// A qualified name without parentheses is not an index element; with
/// them, the qualifier must be what the statement calls the table.
#[test]
fn a_qualified_conflict_target_reads_as_postgresql_reads_it() {
    let cases: [Case<'_>; 10] = [
        (
            "INSERT INTO t AS a (id, n) VALUES (5, 1) ON CONFLICT (a.nope) DO NOTHING",
            &[],
            &[],
            "42601",
            SYNTAX,
            Some(61),
        ),
        (
            "INSERT INTO t AS a (id, n) VALUES (5, 1) ON CONFLICT (a.id) DO NOTHING",
            &[],
            &[],
            "42601",
            SYNTAX,
            Some(59),
        ),
        (
            "INSERT INTO t AS a (id, n) VALUES (5, 1) ON CONFLICT (t.nope) DO NOTHING",
            &[],
            &[],
            "42601",
            SYNTAX,
            Some(61),
        ),
        (
            "INSERT INTO t (id, n) VALUES (5, 1) ON CONFLICT (public.t.nope) DO NOTHING",
            &[],
            &[],
            "42601",
            SYNTAX,
            Some(63),
        ),
        (
            "INSERT INTO t AS a (id, n) VALUES (5, 1) ON CONFLICT (a.nope) DO UPDATE SET n = 2",
            &[],
            &[],
            "42601",
            SYNTAX,
            Some(61),
        ),
        (
            "INSERT INTO t AS a (id, n) VALUES ($1, 1) ON CONFLICT (a.nope) DO NOTHING",
            &["5"],
            &[],
            "42601",
            SYNTAX,
            Some(62),
        ),
        (
            "INSERT INTO t AS a (id, n) VALUES (5, 1) ON CONFLICT ((a.id)) DO NOTHING",
            &[],
            &[],
            "ok",
            "",
            None,
        ),
        (
            "INSERT INTO t AS a (id, n) VALUES (5, 1) ON CONFLICT ((a.nope)) DO NOTHING",
            &[],
            &[],
            "42703",
            "column a.nope does not exist",
            Some(56),
        ),
        (
            "INSERT INTO t AS a (id, n) VALUES (5, 1) ON CONFLICT ((t.nope)) DO NOTHING",
            &[],
            &[],
            "42P01",
            "invalid reference to FROM-clause entry for table \"t\"",
            Some(56),
        ),
        (
            "INSERT INTO t (id, n) VALUES (5, 1) ON CONFLICT ((zz.nope)) DO NOTHING",
            &[],
            &[],
            "42P01",
            "missing FROM-clause entry for table \"zz\"",
            Some(51),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// A target expression's missing column keeps its position when the
/// statement runs with parameters bound.
#[test]
fn a_missing_conflict_column_is_located_with_parameters_bound() {
    let cases: [Case<'_>; 6] = [
        (
            "INSERT INTO t (id, n) VALUES ($1, 1) ON CONFLICT ((nope + 1)) DO NOTHING",
            &["5"],
            &[],
            "42703",
            NOPE,
            Some(52),
        ),
        (
            "INSERT INTO t (id, n) VALUES ($1, 1) ON CONFLICT ((nope + 1)) DO NOTHING",
            &["5"],
            &[23],
            "42703",
            NOPE,
            Some(52),
        ),
        (
            "INSERT INTO t (id, n) VALUES ($1, $2) ON CONFLICT (lower(nope)) DO NOTHING",
            &["5", "1"],
            &[],
            "42703",
            NOPE,
            Some(58),
        ),
        (
            "INSERT INTO t (id, n) VALUES ($1, 1) ON CONFLICT (id) WHERE nope > 0 DO NOTHING",
            &["5"],
            &[],
            "42703",
            NOPE,
            Some(61),
        ),
        (
            "INSERT INTO t (id, n) VALUES (5, 1) ON CONFLICT ((nope + $1)) DO NOTHING",
            &["5"],
            &[],
            "42703",
            NOPE,
            Some(51),
        ),
        (
            "INSERT INTO t (id, n) SELECT $1, 1 ON CONFLICT ((nope + 1)) DO NOTHING",
            &["5"],
            &[],
            "42703",
            NOPE,
            Some(50),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// EXPLAIN prepares the statement it explains, and MERGE is prepared as
/// the other statements are: a minus on an untyped parameter is ambiguous.
#[test]
fn a_sign_on_an_untyped_parameter_is_ambiguous_under_explain_and_in_merge() {
    let cases: [Case<'_>; 6] = [
        (
            "EXPLAIN MERGE INTO t USING t2 ON t.id = t2.id WHEN MATCHED THEN UPDATE SET n = -$1",
            &["1"],
            &[],
            "42725",
            AMBIGUOUS,
            Some(80),
        ),
        (
            "MERGE INTO t USING t2 ON t.id = t2.id WHEN MATCHED THEN UPDATE SET n = -$1",
            &["1"],
            &[],
            "42725",
            AMBIGUOUS,
            Some(72),
        ),
        (
            "EXPLAIN MERGE INTO t USING t2 ON t.id = t2.id WHEN NOT MATCHED THEN INSERT (id, n) \
             VALUES (9, -$1)",
            &["1"],
            &[],
            "42725",
            AMBIGUOUS,
            Some(95),
        ),
        (
            "EXPLAIN UPDATE t SET n = -$1",
            &["1"],
            &[],
            "42725",
            AMBIGUOUS,
            Some(26),
        ),
        (
            "EXPLAIN MERGE INTO t USING t2 ON t.id = t2.id WHEN MATCHED THEN UPDATE SET n = -$1",
            &["1"],
            &[23],
            "ok",
            "",
            None,
        ),
        (
            "EXPLAIN MERGE INTO t USING t2 ON t.id = t2.id WHEN MATCHED THEN UPDATE SET n = +$1",
            &["1"],
            &[],
            "ok",
            "",
            None,
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// The log the published 9.1.0 server left when killed after these
/// statements, before any checkpoint, replays to what it committed; 9.1.0
/// took the rule's qualified target, so it is not a syntax error here:
///
/// ```text
///   CREATE TABLE u (a int PRIMARY KEY, b text)
///   CREATE TABLE src (a int)
///   CREATE RULE r AS ON INSERT TO src DO ALSO
///       INSERT INTO u VALUES (new.a, 'r') ON CONFLICT (u.a) DO NOTHING
///   INSERT INTO u VALUES (5, 'z')
///   INSERT INTO u VALUES (6, 'y')
/// ```
#[test]
fn an_older_release_log_with_a_qualified_conflict_target_replays() {
    use crate::e2e_drop_column_920::{one, start};
    use crate::e2e_error_position_900::{field, query};
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-conflict-target");
    let dir = crate::e2e_table_locks_920::unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    // the second start reads the rule from the checkpoint the first took
    for _ in 0..2 {
        let (mut child, mut s) = start(&dir);
        let u = "SELECT string_agg(a || b, ',' ORDER BY a) FROM u";
        assert_eq!(one(&mut s, u), "5z,6y");
        let rules = "SELECT rulename FROM pg_rules WHERE tablename = 'src'";
        assert_eq!(one(&mut s, rules), "r");
        // what a client sends now is read by this release's grammar
        let msgs = query(
            &mut s,
            "INSERT INTO u VALUES (7, 'c') ON CONFLICT (u.a) DO NOTHING",
        );
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
