//! 9.2.0 — an aggregate CREATE AGGREGATE made with a built-in's name, or
//! several of one name, is chosen by the call's argument types, as on
//! PostgreSQL 18.6: the user's `sum(text)` where no built-in sum takes
//! text, the built-in `sum(integer)` over a user's `sum(int)` unless the
//! search path puts the user's schema before pg_catalog, and among a
//! user's overloads the one of those types. SPG called the built-in.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_user_aggregate_of_a_builtin_name_is_chosen_by_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ta (v text, n int)",
        "INSERT INTO ta VALUES ('a', 1), ('b', 2)",
        "CREATE FUNCTION cat_sf(text, text) RETURNS text LANGUAGE sql \
         AS 'SELECT coalesce($1, '''') || $2'",
        "CREATE AGGREGATE sum(text) (SFUNC = cat_sf, STYPE = text)",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut std::net::TcpStream, pairs: &[(&str, &str)]| {
        for (sql, want) in pairs {
            assert_eq!(rows(s, sql), *want, "{sql}");
        }
    };
    check(
        &mut s,
        &[
            ("SELECT sum(v) FROM ta", "ab\n"),
            ("SELECT sum(n) FROM ta", "3\n"),
            ("SELECT sum(v || 'x'), sum(n) FROM ta", "axbx|3\n"),
            ("SELECT pg_typeof(sum(v)) FROM ta", "text\n"),
        ],
    );
    ok(
        &mut s,
        "CREATE FUNCTION int_sf(int, int) RETURNS int LANGUAGE sql \
         AS 'SELECT coalesce($1, 0) + $2 * 100'",
    );
    ok(
        &mut s,
        "CREATE AGGREGATE sum(int) (SFUNC = int_sf, STYPE = int)",
    );
    ok(
        &mut s,
        "CREATE AGGREGATE max(text) (SFUNC = cat_sf, STYPE = text)",
    );
    check(
        &mut s,
        &[
            ("SELECT sum(n) FROM ta", "3\n"),
            ("SELECT sum(v) FROM ta", "ab\n"),
            ("SELECT max(v) FROM ta", "b\n"),
            ("SELECT sum(v) FILTER (WHERE n > 1) FROM ta", "b\n"),
            ("SELECT sum(v ORDER BY v DESC) FROM ta", "ba\n"),
            (
                "SELECT n, sum(v) FROM ta GROUP BY n ORDER BY n",
                "1|a\n2|b\n",
            ),
        ],
    );
    ok(&mut s, "SET search_path = public, pg_catalog");
    check(&mut s, &[("SELECT sum(n) FROM ta", "300\n")]);
    ok(&mut s, "RESET search_path");
    ok(
        &mut s,
        "CREATE AGGREGATE count(int) (SFUNC = int_sf, STYPE = int)",
    );
    check(
        &mut s,
        &[
            ("SELECT count(n) FROM ta", "300\n"),
            ("SELECT count(v) FROM ta", "2\n"),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
