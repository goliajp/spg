//! 9.2.0 — a view's column defaults, as on PostgreSQL 18.6: `ALTER {VIEW
//! | TABLE} v ALTER COLUMN c SET DEFAULT e` stores one (pg_attrdef,
//! atthasdef, information_schema), checked as a table's is, and an INSERT
//! or UPDATE through the view takes it before the view's table, an
//! INSTEAD OF trigger or a rule sees the row. SPG answered the statement
//! and kept nothing. Also: a view with an unconditional DO INSTEAD rule
//! takes INSERTs, ALTER TABLE subcommands a view cannot take are refused
//! with 42809, a table's `SET DEFAULT` reads an untyped constant as the
//! column's type and refuses a subquery, and under an empty search path
//! (pg_dump's) a view in `public` is still found.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_view_default_is_stored_and_used() {
    check(STORED_AND_USED);
}

#[test]
fn writes_through_a_view_take_its_defaults() {
    check(WRITES_THROUGH);
    check(OMITTED);
}

#[test]
fn defaults_are_checked_as_a_tables_are() {
    check(CHECKED_AS_TABLES_ARE);
}

#[test]
fn subcommands_a_view_cannot_take_are_refused() {
    check(REFUSED_ON_VIEWS);
}

#[test]
fn an_empty_search_path_still_finds_a_public_view() {
    check(EMPTY_PATH);
    check(EMPTY_PATH_WRITES);
}

#[test]
fn a_written_public_view_is_reached_off_the_path() {
    check(PUBLIC_OFF_THE_PATH);
}

#[test]
fn set_config_keeps_an_empty_search_path_empty() {
    check(SET_CONFIG_KEEPS_EMPTY);
}

#[test]
fn a_view_of_another_schema_does_not_stand_in() {
    check(SHADOWED);
}

const STORED_AND_USED: &[(&str, &str)] = &[
    (
        "CREATE TABLE b (id int, c int DEFAULT 1, d text DEFAULT 'bd')",
        "CREATE TABLE",
    ),
    ("CREATE VIEW v AS SELECT id, c, d FROM b", "CREATE VIEW"),
    ("ALTER VIEW v ALTER COLUMN c SET DEFAULT 7", "ALTER VIEW"),
    ("INSERT INTO v (id) VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO v VALUES (2, DEFAULT, DEFAULT)", "INSERT 0 1"),
    ("INSERT INTO v DEFAULT VALUES", "INSERT 0 1"),
    (
        "UPDATE v SET c = DEFAULT, d = DEFAULT WHERE id = 2",
        "UPDATE 1",
    ),
    (
        "SELECT * FROM b ORDER BY id NULLS FIRST",
        "|7|bd\n1|7|bd\n2|7|",
    ),
    (
        "SELECT a.attname, a.atthasdef, pg_get_expr(d.adbin, d.adrelid) FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum WHERE a.attrelid = 'v'::regclass AND a.attnum > 0 ORDER BY a.attnum",
        "id|f|\nc|t|7\nd|f|",
    ),
    (
        "SELECT column_name, column_default FROM information_schema.columns WHERE table_name = 'v' ORDER BY ordinal_position",
        "id|\nc|7\nd|",
    ),
    ("CREATE TABLE lg (x int, y int)", "CREATE TABLE"),
    ("CREATE VIEW w AS SELECT 1 AS x, 2 AS y", "CREATE VIEW"),
    ("ALTER VIEW w ALTER COLUMN y SET DEFAULT 42", "ALTER VIEW"),
    (
        "CREATE FUNCTION wi() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO lg VALUES (NEW.x, NEW.y); RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER wt INSTEAD OF INSERT ON w FOR EACH ROW EXECUTE FUNCTION wi()",
        "CREATE TRIGGER",
    ),
    ("INSERT INTO w (x) VALUES (5)", "INSERT 0 1"),
    ("CREATE VIEW r AS SELECT 1 AS x, 2 AS y", "CREATE VIEW"),
    ("ALTER TABLE r ALTER COLUMN y SET DEFAULT 43", "ALTER TABLE"),
    (
        "CREATE RULE ri AS ON INSERT TO r DO INSTEAD INSERT INTO lg VALUES (NEW.x, NEW.y)",
        "CREATE RULE",
    ),
    ("INSERT INTO r (x) VALUES (6)", "INSERT 0 1"),
    ("SELECT * FROM lg ORDER BY x", "5|42\n6|43"),
    ("ALTER VIEW v ALTER COLUMN c DROP DEFAULT", "ALTER VIEW"),
    ("INSERT INTO v (id) VALUES (9)", "INSERT 0 1"),
    ("SELECT * FROM b WHERE id = 9", "9|1|bd"),
    (
        "ALTER VIEW v ALTER COLUMN nosuch SET DEFAULT 1",
        "ERROR:  42703: column \"nosuch\" of relation \"v\" does not exist",
    ),
    (
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT 'x'",
        "ERROR:  22P02: invalid input syntax for type integer: \"x\"",
    ),
    (
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT (SELECT 1)",
        "ERROR:  0A000: cannot use subquery in DEFAULT expression",
    ),
    (
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT c + 1",
        "ERROR:  0A000: cannot use column reference in DEFAULT expression",
    ),
    ("ALTER VIEW v ALTER COLUMN d SET DEFAULT 5", "ALTER VIEW"),
    (
        "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'v'::regclass",
        "5",
    ),
    (
        "CREATE OR REPLACE VIEW v AS SELECT id, c, d FROM b",
        "CREATE VIEW",
    ),
    (
        "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'v'::regclass",
        "5",
    ),
    ("ALTER VIEW v RENAME COLUMN d TO dd", "ALTER VIEW"),
    (
        "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'v'::regclass",
        "5",
    ),
    ("INSERT INTO v (id) VALUES (10)", "INSERT 0 1"),
    ("SELECT * FROM b WHERE id = 10", "10|1|5"),
    ("CREATE SEQUENCE sq", "CREATE SEQUENCE"),
    ("CREATE VIEW vs AS SELECT id FROM b", "CREATE VIEW"),
    (
        "ALTER VIEW vs ALTER COLUMN id SET DEFAULT nextval('sq')",
        "ALTER VIEW",
    ),
    ("INSERT INTO vs DEFAULT VALUES", "INSERT 0 1"),
    ("SELECT id FROM b WHERE id < 5 ORDER BY id", "1\n1\n2"),
    ("DROP VIEW v", "DROP VIEW"),
];
const WRITES_THROUGH: &[(&str, &str)] = &[
    (
        "CREATE TABLE b (id int, c int DEFAULT 1, d text DEFAULT 'bd')",
        "CREATE TABLE",
    ),
    ("CREATE VIEW nd AS SELECT id, c, d FROM b", "CREATE VIEW"),
    ("INSERT INTO nd VALUES (1, DEFAULT, DEFAULT)", "INSERT 0 1"),
    (
        "UPDATE nd SET d = DEFAULT, c = DEFAULT WHERE id = 1",
        "UPDATE 1",
    ),
    ("SELECT * FROM b", "1||"),
    ("CREATE VIEW v AS SELECT id, c, d FROM b", "CREATE VIEW"),
    ("ALTER VIEW v ALTER COLUMN c SET DEFAULT 7", "ALTER VIEW"),
    ("ALTER VIEW v ALTER COLUMN d SET DEFAULT 'vd'", "ALTER VIEW"),
    (
        "INSERT INTO v VALUES (2, DEFAULT, 'x'), (3, 30, DEFAULT), (4, DEFAULT, DEFAULT)",
        "INSERT 0 3",
    ),
    ("INSERT INTO v (id) SELECT 5", "INSERT 0 1"),
    (
        "INSERT INTO v (id, d) SELECT g, 'sel' FROM generate_series(6, 7) g",
        "INSERT 0 2",
    ),
    (
        "INSERT INTO v (id) VALUES (8) RETURNING *",
        "8|7|vd\nINSERT 0 1",
    ),
    (
        "UPDATE v SET c = DEFAULT WHERE id = 3 RETURNING id, c, d",
        "3|7|vd\nUPDATE 1",
    ),
    (
        "SELECT * FROM b ORDER BY id",
        "1||\n2|7|x\n3|7|vd\n4|7|vd\n5|7|vd\n6|7|sel\n7|7|sel\n8|7|vd",
    ),
    (
        "CREATE VIEW v2 AS SELECT id AS k, d AS dd FROM b WHERE id > 100",
        "CREATE VIEW",
    ),
    (
        "ALTER TABLE v2 ALTER COLUMN dd SET DEFAULT upper('z')",
        "ALTER TABLE",
    ),
    ("INSERT INTO v2 (k) VALUES (101)", "INSERT 0 1"),
    ("SELECT * FROM b WHERE id > 100", "101|1|Z"),
    (
        "ALTER VIEW v ALTER COLUMN c TYPE bigint",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET DATA TYPE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW v ALTER COLUMN c SET NOT NULL",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET NOT NULL cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT 1, ALTER COLUMN d DROP DEFAULT",
        "ALTER VIEW",
    ),
    (
        "SELECT a.attname, a.atthasdef FROM pg_attribute a WHERE a.attrelid = 'v'::regclass AND a.attnum > 0 ORDER BY attnum",
        "id|f\nc|t\nd|f",
    ),
    (
        "SELECT adnum, pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'v'::regclass",
        "2|1",
    ),
    ("CREATE ROLE rv", "CREATE ROLE"),
    ("SET ROLE rv", "SET"),
    (
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT 2",
        "ERROR:  42501: must be owner of view v",
    ),
    ("RESET ROLE", "RESET"),
];
const CHECKED_AS_TABLES_ARE: &[(&str, &str)] = &[
    ("CREATE TABLE b (id int, c int)", "CREATE TABLE"),
    (
        "ALTER TABLE b ALTER COLUMN c SET DEFAULT 'x'",
        "ERROR:  22P02: invalid input syntax for type integer: \"x\"",
    ),
    (
        "ALTER TABLE b ALTER COLUMN c SET DEFAULT (SELECT 1)",
        "ERROR:  0A000: cannot use subquery in DEFAULT expression",
    ),
    (
        "CREATE TABLE b2 (c int DEFAULT 'x')",
        "ERROR:  22P02: invalid input syntax for type integer: \"x\"",
    ),
    (
        "CREATE TABLE b3 (c int DEFAULT (SELECT 1))",
        "ERROR:  0A000: cannot use subquery in DEFAULT expression",
    ),
    ("CREATE TABLE lg (x int, y int)", "CREATE TABLE"),
    ("CREATE VIEW r AS SELECT 1 AS x, 2 AS y", "CREATE VIEW"),
    (
        "CREATE RULE ri AS ON INSERT TO r DO INSTEAD INSERT INTO lg VALUES (NEW.x, NEW.y)",
        "CREATE RULE",
    ),
    ("INSERT INTO r (x) VALUES (6)", "INSERT 0 1"),
    ("INSERT INTO r VALUES (7, 8)", "INSERT 0 1"),
    ("SELECT * FROM lg ORDER BY x", "6|\n7|8"),
];
const REFUSED_ON_VIEWS: &[(&str, &str)] = &[
    ("CREATE TABLE b (id int, c int)", "CREATE TABLE"),
    ("CREATE VIEW v AS SELECT id, c FROM b", "CREATE VIEW"),
    (
        "ALTER TABLE v ALTER COLUMN c TYPE bigint",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET DATA TYPE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v ALTER COLUMN c SET NOT NULL",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET NOT NULL cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v ALTER COLUMN c DROP NOT NULL",
        "ERROR:  42809: ALTER action ALTER COLUMN ... DROP NOT NULL cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v ADD COLUMN x int",
        "ERROR:  42809: ALTER action ADD COLUMN cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v DROP COLUMN c",
        "ERROR:  42809: ALTER action DROP COLUMN cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v ADD CONSTRAINT k CHECK (c > 0)",
        "ERROR:  42809: ALTER action ADD CONSTRAINT cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER TABLE v ALTER COLUMN c SET STATISTICS 10",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET STATISTICS cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW v ALTER COLUMN c SET STATISTICS 10",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET STATISTICS cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW v ADD COLUMN x int",
        "ERROR:  42809: ALTER action ADD COLUMN cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT 1, ALTER COLUMN id SET DEFAULT 2",
        "ALTER VIEW",
    ),
    ("ALTER VIEW v ALTER c SET DEFAULT 3", "ALTER VIEW"),
    (
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT 1, ALTER COLUMN c TYPE bigint",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET DATA TYPE cannot be performed on relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "SELECT adnum, pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'v'::regclass ORDER BY 1",
        "1|2\n2|3",
    ),
];
const EMPTY_PATH: &[(&str, &str)] = &[
    ("CREATE SCHEMA sa", "CREATE SCHEMA"),
    (
        "CREATE TABLE sa.b (id int, c int DEFAULT 1)",
        "CREATE TABLE",
    ),
    (
        "CREATE VIEW public.w AS SELECT id, c FROM sa.b",
        "CREATE VIEW",
    ),
    ("CREATE VIEW sa.v AS SELECT id, c FROM sa.b", "CREATE VIEW"),
    (
        "ALTER TABLE public.w ALTER COLUMN c SET DEFAULT 5",
        "ALTER TABLE",
    ),
    ("ALTER VIEW sa.v ALTER COLUMN c SET DEFAULT 6", "ALTER VIEW"),
    ("SET search_path = ''", "SET"),
    (
        "SELECT c.relname, c.relnatts, a.attname, a.atthasdef FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid WHERE c.relname IN ('w', 'v') AND a.attnum > 0 ORDER BY 1, a.attnum",
        "v|2|id|f\nv|2|c|t\nw|2|id|f\nw|2|c|t",
    ),
    (
        "SELECT c.relname, d.adnum, pg_catalog.pg_get_expr(d.adbin, d.adrelid) FROM pg_catalog.pg_attrdef d JOIN pg_catalog.pg_class c ON c.oid = d.adrelid WHERE c.relname IN ('w', 'v') ORDER BY 1",
        "v|2|6\nw|2|5",
    ),
    ("INSERT INTO public.w (id) VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO sa.v (id) VALUES (2)", "INSERT 0 1"),
    (
        "ALTER VIEW public.w ALTER COLUMN c SET DEFAULT pg_catalog.abs(-9)",
        "ALTER VIEW",
    ),
    ("INSERT INTO public.w (id) VALUES (3)", "INSERT 0 1"),
    ("SELECT id, c FROM sa.b ORDER BY id", "1|5\n2|6\n3|9"),
    ("RESET search_path", "RESET"),
];
const EMPTY_PATH_WRITES: &[(&str, &str)] = &[
    ("CREATE SCHEMA sa", "CREATE SCHEMA"),
    (
        "CREATE TABLE sa.b (id int, c int DEFAULT 1)",
        "CREATE TABLE",
    ),
    (
        "CREATE VIEW public.w AS SELECT id, c FROM sa.b",
        "CREATE VIEW",
    ),
    ("CREATE TABLE public.t (id int)", "CREATE TABLE"),
    ("SET search_path = ''", "SET"),
    ("INSERT INTO public.w (id) VALUES (1)", "INSERT 0 1"),
    ("INSERT INTO public.t (id) VALUES (1)", "INSERT 0 1"),
    ("SELECT * FROM public.w", "1|1"),
    ("UPDATE public.w SET c = 3", "UPDATE 1"),
    ("RESET search_path", "RESET"),
];
const OMITTED: &[(&str, &str)] = &[
    ("CREATE TABLE b (a int, c int)", "CREATE TABLE"),
    ("CREATE VIEW v AS SELECT a, c FROM b", "CREATE VIEW"),
    ("ALTER VIEW v ALTER COLUMN c SET DEFAULT 7", "ALTER VIEW"),
    ("INSERT INTO v (a) VALUES (1)", "INSERT 0 1"),
    ("ALTER TABLE v ALTER COLUMN a SET DEFAULT 9", "ALTER TABLE"),
    ("INSERT INTO v (c) VALUES (2)", "INSERT 0 1"),
    ("SELECT * FROM b ORDER BY a", "1|7\n9|2"),
    ("ALTER VIEW IF EXISTS v RENAME TO vv", "ALTER VIEW"),
    ("SELECT count(*) FROM vv", "2"),
    (
        "ALTER SEQUENCE IF EXISTS nosuch RENAME TO z",
        "ALTER SEQUENCE",
    ),
    ("CREATE SEQUENCE s9", "CREATE SEQUENCE"),
    (
        "ALTER SEQUENCE IF EXISTS s9 RENAME TO s9x",
        "ALTER SEQUENCE",
    ),
    (
        "SELECT relname FROM pg_class WHERE relname LIKE 's9%'",
        "s9x",
    ),
    (
        "ALTER MATERIALIZED VIEW IF EXISTS vv RENAME TO q",
        "ERROR:  42809: \"vv\" is not a materialized view",
    ),
    (
        "ALTER VIEW IF EXISTS b OWNER TO postgres",
        "ERROR:  42809: \"b\" is not a view",
    ),
    (
        "ALTER SEQUENCE IF EXISTS b OWNER TO postgres",
        "ERROR:  42809: \"b\" is not a sequence",
    ),
    ("ALTER TABLE vv ALTER COLUMN a DROP DEFAULT", "ALTER TABLE"),
    ("INSERT INTO vv (c) VALUES (3)", "INSERT 0 1"),
    ("SELECT * FROM b ORDER BY a NULLS FIRST", "|3\n1|7\n9|2"),
    ("ALTER TABLE s9x RENAME TO s9y", "ALTER TABLE"),
    ("ALTER TABLE s9y OWNER TO postgres", "ALTER TABLE"),
    (
        "SELECT relname FROM pg_class WHERE relname LIKE 's9%'",
        "s9y",
    ),
];

const SHADOWED: &[(&str, &str)] = &[
    ("CREATE SCHEMA sa", "CREATE SCHEMA"),
    ("CREATE TABLE b (id serial, c int)", "CREATE TABLE"),
    ("CREATE VIEW public.w AS SELECT id, c FROM b", "CREATE VIEW"),
    ("CREATE VIEW sa.w AS SELECT 1 AS other", "CREATE VIEW"),
    (
        "ALTER VIEW public.w ALTER COLUMN c SET DEFAULT 5",
        "ALTER VIEW",
    ),
    ("SET search_path = sa, public", "SET"),
    (
        "SELECT a.attname, a.atthasdef FROM pg_catalog.pg_attribute a WHERE a.attrelid = 'public.w'::regclass AND a.attnum > 0 ORDER BY a.attnum",
        "id|f\nc|t",
    ),
    (
        "SELECT adnum, pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'public.w'::regclass",
        "2|5",
    ),
    (
        "SELECT relnatts FROM pg_class WHERE oid = 'public.w'::regclass",
        "2",
    ),
    (
        "SELECT column_name, column_default FROM information_schema.columns WHERE table_schema = 'public' AND table_name = 'w' ORDER BY ordinal_position",
        "id|\nc|5",
    ),
    ("INSERT INTO public.w (id) VALUES (10)", "INSERT 0 1"),
    ("SELECT id, c FROM b", "10|5"),
    ("RESET search_path", "RESET"),
];

const PUBLIC_OFF_THE_PATH: &[(&str, &str)] = &[
    ("CREATE TABLE b (id int, c int)", "CREATE TABLE"),
    ("CREATE VIEW public.w AS SELECT id, c FROM b", "CREATE VIEW"),
    ("CREATE SEQUENCE public.sq", "CREATE SEQUENCE"),
    ("SELECT pg_catalog.set_config('search_path', '', false)", ""),
    ("ALTER VIEW public.w OWNER TO postgres", "ALTER VIEW"),
    ("ALTER TABLE public.w OWNER TO postgres", "ALTER TABLE"),
    ("COMMENT ON VIEW public.w IS 'x'", "COMMENT"),
    ("ALTER VIEW public.w RENAME COLUMN c TO c2", "ALTER VIEW"),
    (
        "ALTER VIEW public.w SET (security_barrier = true)",
        "ALTER VIEW",
    ),
    (
        "ALTER VIEW public.w ALTER COLUMN c2 SET DEFAULT 5",
        "ALTER VIEW",
    ),
    (
        "ALTER TABLE ONLY public.w ALTER COLUMN id SET DEFAULT 6",
        "ALTER TABLE",
    ),
    (
        "ALTER SEQUENCE public.sq OWNER TO postgres",
        "ALTER SEQUENCE",
    ),
    ("SELECT pg_catalog.setval('public.sq', 3, true)", "3"),
    ("INSERT INTO public.w DEFAULT VALUES", "INSERT 0 1"),
    ("UPDATE public.w SET c2 = DEFAULT", "UPDATE 1"),
    ("SELECT * FROM public.b", "6|5"),
    ("ALTER VIEW public.w RENAME TO w2", "ALTER VIEW"),
    (
        "SELECT relname FROM pg_catalog.pg_class WHERE relname IN ('w', 'w2')",
        "w2",
    ),
];
const SET_CONFIG_KEEPS_EMPTY: &[(&str, &str)] = &[
    ("SELECT set_config('search_path', '', false)", ""),
    ("SHOW search_path", ""),
    ("SET search_path = ''", "SET"),
    ("SHOW search_path", "\"\""),
    ("SELECT current_setting('search_path')", "\"\""),
    ("SELECT set_config('search_path', 'a, b', false)", "a, b"),
    ("SHOW search_path", "a, b"),
    (
        "SELECT set_config('search_path', '\"A\", b', false)",
        "\"A\", b",
    ),
    (
        "SELECT set_config('session_replication_role', 'replica', false)",
        "replica",
    ),
    (
        "SELECT set_config('datestyle', 'iso, mdy', false)",
        "ISO, MDY",
    ),
    ("SELECT set_config('work_mem', '8MB', false)", "8MB"),
    ("SELECT set_config('work_mem', '8192', false)", "8MB"),
    ("SELECT set_config('enable_seqscan', 'off', false)", "off"),
    ("SELECT set_config('application_name', '', false)", ""),
    (
        "SELECT set_config('statement_timeout', '1min', false)",
        "1min",
    ),
];
