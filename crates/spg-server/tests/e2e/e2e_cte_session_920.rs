//! 9.2.0 — a WITH query, its recursive form and an aggregate answer as the
//! session that runs them, as on PostgreSQL 18.6: in its time zone and
//! DateStyle, with its `SET` parameters, as the role in effect and under
//! that role's row security, and with every named time zone. SPG ran a
//! CTE as the superuser with none of the session's settings, so a role
//! read rows its policy hides through a CTE, `current_user` there said
//! `admin`, times came out in UTC, and a named zone inside an aggregate or
//! a CTE was "not recognized"; an aggregate's result ignored the zone
//! and its arguments the role. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cte_keeps_the_sessions_settings() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "SET TIME ZONE 'Asia/Tokyo'",
        "SET DateStyle = 'SQL, DMY'",
        "SET app.x = 'hello'",
        "CREATE TABLE cz (t timestamptz, d date)",
        "INSERT INTO cz VALUES ('2020-01-01 00:00+00', '2020-02-03')",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "WITH w AS (SELECT t, d FROM cz) SELECT t::text || '|' || d::text FROM w",
        "WITH w AS (SELECT t::text AS a, d::text AS b FROM cz) SELECT a || '|' || b FROM w",
    ] {
        assert_eq!(
            one(&mut s, sql),
            "01/01/2020 09:00:00 JST|03/02/2020",
            "{sql}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "WITH w AS (SELECT current_setting('app.x') AS v) SELECT v FROM w"
        ),
        "hello"
    );
    ok(&mut s, "RESET DateStyle");
    // an aggregate's result, and its arguments, are the session's too
    assert_eq!(
        one(
            &mut s,
            "SELECT max(t)::text || '|' || string_agg(current_setting('app.x'), ',') FROM cz"
        ),
        "2020-01-01 09:00:00+09|hello"
    );
    ok(&mut s, "CREATE TABLE ag (k int, t timestamptz)");
    ok(
        &mut s,
        "INSERT INTO ag VALUES (1, '2020-01-01 00:00+00'), (2, '2020-01-01 20:00+00')",
    );
    for (sql, want) in [
        (
            "SELECT max(t)::text FROM ag GROUP BY k ORDER BY 1",
            "2020-01-01 09:00:00+09,2020-01-02 05:00:00+09",
        ),
        (
            "SELECT k FROM ag GROUP BY k HAVING max(t)::text LIKE '2020-01-02%'",
            "2",
        ),
        (
            "SELECT k FROM ag GROUP BY k \
             ORDER BY CASE WHEN current_setting('app.x') = 'hello' THEN k ELSE -k END DESC",
            "2,1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "SELECT max(t AT TIME ZONE 'Pacific/Honolulu')::text FROM cz",
        "WITH w AS (SELECT t AT TIME ZONE 'Pacific/Honolulu' AS l FROM cz) SELECT l::text FROM w",
    ] {
        assert_eq!(one(&mut s, sql), "2019-12-31 14:00:00", "{sql}");
    }
    let _ = child.kill();
}

#[test]
fn a_cte_reads_as_the_role_in_effect() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE docs (owner text, body text)",
        "INSERT INTO docs VALUES ('cr_a', 'a1'), ('cr_b', 'b1')",
        "ALTER TABLE docs ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY own ON docs USING (owner = current_user)",
        "CREATE ROLE cr_a NOLOGIN",
        "GRANT SELECT, INSERT, UPDATE, DELETE ON docs TO cr_a",
        "CREATE TEMP TABLE tt (x int)",
        "SET ROLE cr_a",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "WITH w AS (SELECT body FROM docs) SELECT string_agg(body, ',') FROM w"
        ),
        "a1"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(current_user::text, ',') FROM docs"
        ),
        "cr_a"
    );
    assert_eq!(
        one(
            &mut s,
            "WITH w AS (SELECT has_table_privilege('docs', 'SELECT') AS p) SELECT p FROM w"
        ),
        "t"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT bool_and(has_table_privilege('docs', 'TRUNCATE')) FROM docs"
        ),
        "f"
    );
    // a temporary table another role made is still that role's
    assert_eq!(
        crate::e2e_drop_column_920::err(&mut s, "SELECT x FROM tt"),
        "42501 permission denied for table tt"
    );
    assert_eq!(
        one(
            &mut s,
            "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r WHERE n < 2) \
             SELECT string_agg(n || ':' || current_user, ' ' ORDER BY n) FROM r"
        ),
        "1:cr_a 2:cr_a"
    );
    assert_eq!(
        one(
            &mut s,
            "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r \
             WHERE n < 3 AND current_user = 'cr_a') SELECT max(n) FROM r"
        ),
        "3"
    );
    assert_eq!(
        one(
            &mut s,
            "WITH x AS (UPDATE docs SET body = body || '!' RETURNING body, current_user AS u) \
             SELECT string_agg(body || ':' || u, ',') FROM x"
        ),
        "a1!:cr_a"
    );
    ok(
        &mut s,
        "WITH w AS (SELECT current_user::text AS u) \
         UPDATE docs SET body = body || (SELECT u FROM w) WHERE owner = 'cr_a'",
    );
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(body, ',' ORDER BY body) FROM docs"
        ),
        "a1!cr_a,b1"
    );
    let _ = child.kill();
}

/// A view's body reads with its owner's privileges, but `current_user`
/// there, and in the row security it applies, is the reader.
#[test]
fn a_view_reads_as_its_owner_for_the_reader() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE vo2 NOLOGIN",
        "CREATE ROLE vu2 NOLOGIN",
        "GRANT CREATE ON SCHEMA public TO vo2",
        "CREATE TABLE vb (owner text, body text)",
        "INSERT INTO vb VALUES ('vo2', 'o'), ('vu2', 'u'), ('x', 'x')",
        "ALTER TABLE vb ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON vb USING (owner = current_user)",
        "GRANT SELECT ON vb TO vo2",
        "SET ROLE vo2",
        "CREATE VIEW vv AS SELECT body, current_user AS cu FROM vb",
        "GRANT SELECT ON vv TO vu2",
        "SET ROLE vu2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT string_agg(body || '|' || cu, ',') FROM vv"),
        "u|vu2"
    );
    let _ = child.kill();
}

/// The session reaches the recursive term of a CTE, a WITH under an
/// UPDATE, the role store and the policies a view's owner is subject to.
#[test]
fn every_road_through_a_cte_keeps_the_session() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "SET DateStyle = 'SQL, DMY'",
        "CREATE TABLE cz (d date, note text)",
        "INSERT INTO cz VALUES ('2020-02-03', '')",
        "WITH w AS (SELECT d::text AS v FROM cz) UPDATE cz SET note = (SELECT v FROM w)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "WITH RECURSIVE r(n, s) AS (SELECT 1, ''::text UNION ALL \
             SELECT n + 1, (SELECT d::text FROM cz) FROM r WHERE n < 2) SELECT max(s) FROM r"
        ),
        "03/02/2020"
    );
    assert_eq!(one(&mut s, "SELECT note FROM cz"), "03/02/2020");
    // beside a data-modifying CTE too
    assert_eq!(
        one(
            &mut s,
            "WITH x AS (UPDATE cz SET note = 'n' RETURNING 1), \
             y AS (SELECT d::text AS v FROM cz) SELECT v FROM y"
        ),
        "03/02/2020"
    );
    for sql in [
        "RESET DateStyle",
        "CREATE ROLE lr_a NOLOGIN",
        "CREATE ROLE lr_o NOLOGIN",
        "CREATE TABLE lt (owner text, body text)",
        "INSERT INTO lt VALUES ('x', 'x1'), ('lr_a', 'a1')",
        "ALTER TABLE lt ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON lt USING (owner = current_user)",
        "CREATE VIEW lv_admin AS SELECT body FROM lt",
        "GRANT SELECT ON lv_admin TO lr_a",
        "ALTER TABLE lt OWNER TO lr_o",
        "GRANT CREATE ON SCHEMA public TO lr_o",
        "SET ROLE lr_o",
        "CREATE VIEW lv_own AS SELECT body FROM lt",
        "GRANT SELECT ON lv_own TO lr_a",
        "RESET ROLE",
        "GRANT UPDATE, SELECT ON cz TO lr_a",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "WITH w AS (SELECT count(*) AS c FROM pg_roles WHERE rolname = 'lr_a') SELECT c FROM w"
        ),
        "1"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FILTER (WHERE pg_has_role('lr_a', 'USAGE')) FROM cz"
        ),
        "1"
    );
    // a view whose owner bypasses the policy, or owns the table, is not
    // filtered for its reader
    ok(&mut s, "SET ROLE lr_a");
    for view in ["lv_admin", "lv_own"] {
        assert_eq!(
            one(
                &mut s,
                &format!("SELECT string_agg(body, ',' ORDER BY body) FROM {view}")
            ),
            "a1,x1",
            "{view}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "WITH x AS (UPDATE cz SET note = 'm' RETURNING 1) \
             SELECT string_agg(body, ',' ORDER BY body) FROM lv_own"
        ),
        "a1,x1"
    );
    ok(&mut s, "RESET ROLE");
    let _ = child.kill();
}
