//! 9.2.0 — what a table keeps (a column's default, a generated column, a
//! CHECK, an index's expression and predicate) and a domain's CHECK, a
//! policy and a trigger's WHEN call the function the search path reached
//! when they were made, as PostgreSQL 18.6 does.
//!
//! They named it by the bare name and looked it up again on every use, so
//! after the path changed an INSERT failed (`function uf(text) does not
//! exist`, 9.1.0 too), and once a namesake was made in a schema on the new
//! path the default silently called it (100 where PostgreSQL gives 3) and
//! the CHECK refused rows it should take; the definitions named the
//! namesake (`public.uf(s)`). Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const SETUP: [&str; 17] = [
    "CREATE SCHEMA us",
    "CREATE FUNCTION us.uf(x text) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT length(x)'",
    "CREATE FUNCTION us.tf() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN new; END'",
    "SET search_path = us, public",
    "CREATE DOMAIN dd AS text CHECK (uf(VALUE) < 5)",
    "CREATE TABLE ut (id int, s text CONSTRAINT c1 CHECK (uf(s) < 7), a int DEFAULT uf('xyz'), \
     g int GENERATED ALWAYS AS (uf(s)) STORED, d dd, t2 text CHECK (uf(t2) < 3), CHECK (uf(s) < 5))",
    "CREATE INDEX ut_x ON ut (uf(s))",
    "CREATE INDEX ut_p ON ut (id) WHERE uf(s) > 1",
    "CREATE POLICY up ON ut USING (uf(s) > 0)",
    "CREATE POLICY up2 ON ut WITH CHECK (uf(s) < 8)",
    "CREATE TRIGGER utt BEFORE INSERT ON ut FOR EACH ROW WHEN (uf(new.s) > 0) EXECUTE FUNCTION tf()",
    "ALTER TABLE ut ADD COLUMN b int DEFAULT uf('ab'), ADD CONSTRAINT c2 CHECK (uf(s) < 9)",
    "ALTER TABLE ut ALTER COLUMN id SET DEFAULT uf('q')",
    "ALTER TABLE ut ADD COLUMN t3 text CHECK (uf(t3) < 4), ADD COLUMN t4 text CONSTRAINT c4 CHECK (uf(t4) < 6)",
    "ALTER DOMAIN dd ADD CONSTRAINT dd2 CHECK (uf(VALUE) < 9)",
    "ALTER POLICY up ON ut USING (uf(s) >= 0)",
    // a namesake ahead on the path the session then takes
    "CREATE FUNCTION public.uf(x text) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT 100'",
];

const SHOWN: [&str; 10] = [
    "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'us.ut'::regclass ORDER BY adnum",
    "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'us.ut'::regclass ORDER BY 1",
    "SELECT pg_get_expr(conbin, conrelid) FROM pg_constraint WHERE conrelid = 'us.ut'::regclass ORDER BY 1",
    "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE contypid = 'us.dd'::regtype ORDER BY 1",
    "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i WHERE i.indrelid = 'us.ut'::regclass ORDER BY 1",
    "SELECT pg_get_expr(polqual, polrelid) FROM pg_policy WHERE polname = 'up'",
    "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgname = 'utt'",
    "SELECT generation_expression FROM information_schema.columns WHERE column_name = 'g'",
    "SELECT pg_get_expr(polwithcheck, polrelid) FROM pg_policy WHERE polname = 'up2'",
    "SELECT column_default FROM information_schema.columns WHERE column_name = 'a'",
];

#[test]
fn a_stored_expression_calls_the_function_it_was_made_with() {
    let mut e = Engine::new();
    for sql in SETUP {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        ("SET search_path = public", ""),
        ("INSERT INTO us.ut (s, d) VALUES ('abcd', 'abc')", ""),
        ("SELECT id, a, g, d, b FROM us.ut", "1|3|4|abc|2"),
        (
            "INSERT INTO us.ut (id, s) VALUES (2, 'abcdef')",
            "ERROR:  23514: new row for relation \"ut\" violates check constraint \"ut_s_check\"\n\
             DETAIL:  Failing row contains (2, abcdef, 3, 6, null, null, 2, null, null).",
        ),
        (
            "INSERT INTO us.ut (id, d) VALUES (3, 'abcdef')",
            "ERROR:  23514: value for domain us.dd violates check constraint \"dd_check\"",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    // named with its schema where the path does not reach it, as pg_dump reads them
    run(&mut e, "SET search_path = ''");
    let qualified = [
        "us.uf('q'::text)\nus.uf('xyz'::text)\nus.uf(s)\nus.uf('ab'::text)",
        "CHECK ((us.uf(s) < 5))\nCHECK ((us.uf(s) < 7))\nCHECK ((us.uf(s) < 9))\nCHECK ((us.uf(t2) < 3))\nCHECK ((us.uf(t3) < 4))\nCHECK ((us.uf(t4) < 6))",
        "(us.uf(s) < 5)\n(us.uf(s) < 7)\n(us.uf(s) < 9)\n(us.uf(t2) < 3)\n(us.uf(t3) < 4)\n(us.uf(t4) < 6)",
        "CHECK ((us.uf(VALUE) < 5))\nCHECK ((us.uf(VALUE) < 9))",
        "CREATE INDEX ut_p ON us.ut USING btree (id) WHERE (us.uf(s) > 1)\n\
         CREATE INDEX ut_x ON us.ut USING btree (us.uf(s))",
        "(us.uf(s) >= 0)",
        "CREATE TRIGGER utt BEFORE INSERT ON us.ut FOR EACH ROW WHEN ((us.uf(new.s) > 0)) \
         EXECUTE FUNCTION us.tf()",
        "us.uf(s)",
        "(us.uf(s) < 8)",
        "us.uf('xyz'::text)",
    ];
    for (sql, want) in SHOWN.iter().zip(qualified) {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    // and bare where it does
    run(&mut e, "SET search_path = us, public");
    for (sql, want) in SHOWN.iter().zip(qualified) {
        let bare = want.replace("us.uf", "uf").replace("us.tf", "tf");
        assert_eq!(run(&mut e, sql), bare, "{sql}");
    }
}

/// A partial unique index's predicate calling a user function is the
/// arbiter `ON CONFLICT … WHERE` names, however the clause's path writes it,
/// and a row is held to it only where the predicate holds: the predicate
/// was computed without the catalog, so the call failed, every row read as
/// outside the index, and the INSERT the clause should skip was refused as
/// a duplicate (9.1.0 refused the first INSERT itself).
#[test]
fn a_partial_index_over_a_user_function_arbitrates() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE SCHEMA us", ""),
        (
            "CREATE FUNCTION us.pp(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT x % 10'",
            "",
        ),
        ("SET search_path = us, public", ""),
        ("CREATE TABLE pw (n int, k int)", ""),
        ("CREATE UNIQUE INDEX pw_k ON pw (k) WHERE pp(n) > 1", ""),
        ("INSERT INTO pw VALUES (5, 1)", ""),
        (
            "INSERT INTO pw VALUES (5, 1) ON CONFLICT (k) WHERE pp(n) > 1 DO NOTHING",
            "",
        ),
        // outside the index: pp(11) is 1
        ("INSERT INTO pw VALUES (11, 1)", ""),
        ("SET search_path = public", ""),
        (
            "INSERT INTO us.pw VALUES (5, 1) ON CONFLICT (k) WHERE us.pp(n) > 1 DO NOTHING",
            "",
        ),
        ("SELECT count(*) FROM us.pw", "2"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
