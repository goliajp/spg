//! 9.2.0 — `DROP SEQUENCE` refuses while something depends on the
//! sequence, as on PostgreSQL 18.6: a table's or a view's column default
//! drawing from it (a serial column's included) and a view reading it,
//! each named in the DETAIL in creation order, the last sequence named
//! first; CASCADE takes them with it and says so. SPG dropped the
//! sequence and left the defaults drawing from nothing; a serial column's
//! sequence could not be dropped at all.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn each_kind_of_dependent_holds_the_sequence() {
    check(EACH_KIND);
    check(FIRST_SEEN);
}

#[test]
fn dependents_are_listed_as_postgres_lists_them() {
    check(ORDER_AND_NAMES);
    check(MATERIALIZED);
}

const EACH_KIND: &[(&str, &str)] = &[
    ("CREATE SEQUENCE s1", "CREATE SEQUENCE"),
    (
        "CREATE TABLE t1 (id int DEFAULT nextval('s1'), b int)",
        "CREATE TABLE",
    ),
    (
        "DROP SEQUENCE s1",
        "ERROR:  2BP01: cannot drop sequence s1 because other objects depend on it\nDETAIL:  default value for column id of table t1 depends on sequence s1\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "DROP SEQUENCE s1 RESTRICT",
        "ERROR:  2BP01: cannot drop sequence s1 because other objects depend on it\nDETAIL:  default value for column id of table t1 depends on sequence s1\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("CREATE SEQUENCE s2", "CREATE SEQUENCE"),
    ("CREATE VIEW v2 AS SELECT last_value FROM s2", "CREATE VIEW"),
    ("CREATE VIEW v2b AS SELECT * FROM v2", "CREATE VIEW"),
    (
        "DROP SEQUENCE s2",
        "ERROR:  2BP01: cannot drop sequence s2 because other objects depend on it\nDETAIL:  view v2 depends on sequence s2\nview v2b depends on view v2\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("CREATE SEQUENCE s3", "CREATE SEQUENCE"),
    ("CREATE TABLE b3 (id int)", "CREATE TABLE"),
    ("CREATE VIEW v3 AS SELECT id FROM b3", "CREATE VIEW"),
    (
        "ALTER VIEW v3 ALTER COLUMN id SET DEFAULT nextval('s3')",
        "ALTER VIEW",
    ),
    (
        "DROP SEQUENCE s3",
        "ERROR:  2BP01: cannot drop sequence s3 because other objects depend on it\nDETAIL:  default value for column id of view v3 depends on sequence s3\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("CREATE TABLE t4 (id serial)", "CREATE TABLE"),
    (
        "DROP SEQUENCE t4_id_seq",
        "ERROR:  2BP01: cannot drop sequence t4_id_seq because other objects depend on it\nDETAIL:  default value for column id of table t4 depends on sequence t4_id_seq\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("DROP SEQUENCE t4_id_seq CASCADE", "DROP SEQUENCE"),
    ("CREATE SEQUENCE s5", "CREATE SEQUENCE"),
    (
        "CREATE TABLE t5 (a int DEFAULT nextval('s5'), b int DEFAULT nextval('s5'))",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE t5b (a bigint DEFAULT nextval('s5'::regclass))",
        "CREATE TABLE",
    ),
    (
        "DROP SEQUENCE s5",
        "ERROR:  2BP01: cannot drop sequence s5 because other objects depend on it\nDETAIL:  default value for column a of table t5 depends on sequence s5\ndefault value for column b of table t5 depends on sequence s5\ndefault value for column a of table t5b depends on sequence s5\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "DROP SEQUENCE s1, s5",
        "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\nDETAIL:  default value for column a of table t5 depends on sequence s5\ndefault value for column b of table t5 depends on sequence s5\ndefault value for column a of table t5b depends on sequence s5\ndefault value for column id of table t1 depends on sequence s1\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "DROP SEQUENCE IF EXISTS nosuch, s1",
        "ERROR:  2BP01: cannot drop sequence s1 because other objects depend on it\nDETAIL:  default value for column id of table t1 depends on sequence s1\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("DROP SEQUENCE s1 CASCADE", "DROP SEQUENCE"),
    (
        "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 't1'::regclass",
        "",
    ),
    ("INSERT INTO t1 (b) VALUES (1)", "INSERT 0 1"),
    ("SELECT * FROM t1", "|1"),
    ("DROP SEQUENCE s2 CASCADE", "DROP SEQUENCE"),
    (
        "SELECT relname FROM pg_class WHERE relname IN ('v2', 'v2b')",
        "",
    ),
    ("DROP SEQUENCE s3 CASCADE", "DROP SEQUENCE"),
    (
        "SELECT count(*) FROM pg_attrdef WHERE adrelid = 'v3'::regclass",
        "0",
    ),
    ("DROP SEQUENCE s5 CASCADE", "DROP SEQUENCE"),
    (
        "SELECT count(*) FROM pg_attrdef WHERE adrelid IN ('t5'::regclass, 't5b'::regclass)",
        "0",
    ),
    ("CREATE SEQUENCE s6", "CREATE SEQUENCE"),
    (
        "CREATE FUNCTION f6() RETURNS bigint LANGUAGE sql AS $$ SELECT nextval('s6') $$",
        "CREATE FUNCTION",
    ),
    ("DROP SEQUENCE s6", "DROP SEQUENCE"),
    ("CREATE SEQUENCE s7", "CREATE SEQUENCE"),
    ("CREATE TABLE t7 (id int)", "CREATE TABLE"),
    ("ALTER SEQUENCE s7 OWNED BY t7.id", "ALTER SEQUENCE"),
    ("DROP SEQUENCE s7", "DROP SEQUENCE"),
    ("SELECT count(*) FROM pg_class WHERE relname = 's7'", "0"),
];
const ORDER_AND_NAMES: &[(&str, &str)] = &[
    ("CREATE SEQUENCE m", "CREATE SEQUENCE"),
    ("CREATE VIEW mv AS SELECT last_value FROM m", "CREATE VIEW"),
    (
        "CREATE TABLE mt (a int DEFAULT nextval('m'))",
        "CREATE TABLE",
    ),
    ("CREATE TABLE mb (id int)", "CREATE TABLE"),
    ("CREATE VIEW mvd AS SELECT id FROM mb", "CREATE VIEW"),
    (
        "ALTER VIEW mvd ALTER COLUMN id SET DEFAULT nextval('m')",
        "ALTER VIEW",
    ),
    (
        "CREATE TABLE mt2 (a int, b int DEFAULT nextval('m'))",
        "CREATE TABLE",
    ),
    (
        "DROP SEQUENCE m",
        "ERROR:  2BP01: cannot drop sequence m because other objects depend on it\nDETAIL:  view mv depends on sequence m\ndefault value for column a of table mt depends on sequence m\ndefault value for column id of view mvd depends on sequence m\ndefault value for column b of table mt2 depends on sequence m\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("DROP SEQUENCE m CASCADE", "DROP SEQUENCE"),
    ("CREATE SEQUENCE x1", "CREATE SEQUENCE"),
    ("CREATE SEQUENCE x2", "CREATE SEQUENCE"),
    ("CREATE SEQUENCE x3", "CREATE SEQUENCE"),
    (
        "CREATE TABLE xt (a int DEFAULT nextval('x2'), b int DEFAULT nextval('x1'), c int DEFAULT nextval('x3'))",
        "CREATE TABLE",
    ),
    (
        "DROP SEQUENCE x1, x2, x3",
        "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\nDETAIL:  default value for column c of table xt depends on sequence x3\ndefault value for column a of table xt depends on sequence x2\ndefault value for column b of table xt depends on sequence x1\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "DROP SEQUENCE x3, x1",
        "ERROR:  2BP01: cannot drop desired object(s) because other objects depend on them\nDETAIL:  default value for column b of table xt depends on sequence x1\ndefault value for column c of table xt depends on sequence x3\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("DROP SEQUENCE x1, x2, x3 CASCADE", "DROP SEQUENCE"),
    ("CREATE SCHEMA sq", "CREATE SCHEMA"),
    ("CREATE SEQUENCE sq.s", "CREATE SEQUENCE"),
    (
        "CREATE TABLE st (a int DEFAULT nextval('sq.s'))",
        "CREATE TABLE",
    ),
    (
        "DROP SEQUENCE sq.s",
        "ERROR:  2BP01: cannot drop sequence sq.s because other objects depend on it\nDETAIL:  default value for column a of table st depends on sequence sq.s\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("SET search_path = sq, public", "SET"),
    (
        "DROP SEQUENCE s",
        "ERROR:  2BP01: cannot drop sequence s because other objects depend on it\nDETAIL:  default value for column a of table st depends on sequence s\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("RESET search_path", "RESET"),
    ("CREATE SEQUENCE y", "CREATE SEQUENCE"),
    (
        "CREATE TABLE yt (a int DEFAULT nextval('y'))",
        "CREATE TABLE",
    ),
    ("BEGIN", "BEGIN"),
    ("DROP SEQUENCE y CASCADE", "DROP SEQUENCE"),
    ("ROLLBACK", "ROLLBACK"),
    (
        "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'yt'::regclass",
        "nextval('y'::regclass)",
    ),
];
const FIRST_SEEN: &[(&str, &str)] = &[
    ("CREATE SEQUENCE sq", "CREATE SEQUENCE"),
    (
        "CREATE TABLE t (id int DEFAULT nextval('sq'))",
        "CREATE TABLE",
    ),
    (
        "DROP SEQUENCE sq",
        "ERROR:  2BP01: cannot drop sequence sq because other objects depend on it\nDETAIL:  default value for column id of table t depends on sequence sq\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("CREATE SEQUENCE sq2", "CREATE SEQUENCE"),
    (
        "CREATE VIEW vq AS SELECT last_value FROM sq2",
        "CREATE VIEW",
    ),
    (
        "DROP SEQUENCE sq2",
        "ERROR:  2BP01: cannot drop sequence sq2 because other objects depend on it\nDETAIL:  view vq depends on sequence sq2\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("DROP SEQUENCE sq CASCADE", "DROP SEQUENCE"),
    (
        "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 't'::regclass",
        "",
    ),
];

const MATERIALIZED: &[(&str, &str)] = &[
    ("CREATE SEQUENCE s", "CREATE SEQUENCE"),
    (
        "CREATE MATERIALIZED VIEW mm AS SELECT last_value FROM s",
        "SELECT 1",
    ),
    ("CREATE VIEW mv2 AS SELECT * FROM mm", "CREATE VIEW"),
    (
        "DROP SEQUENCE s",
        "ERROR:  2BP01: cannot drop sequence s because other objects depend on it\nDETAIL:  materialized view mm depends on sequence s\nview mv2 depends on materialized view mm\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("DROP SEQUENCE s CASCADE", "DROP SEQUENCE"),
    (
        "SELECT count(*) FROM pg_class WHERE relname IN ('mm', 'mv2')",
        "0",
    ),
    (
        "SELECT count(*) FROM pg_matviews WHERE matviewname = 'mm'",
        "0",
    ),
    ("CREATE MATERIALIZED VIEW mm AS SELECT 1 AS a", "SELECT 1"),
    ("SELECT a FROM mm", "1"),
    ("CREATE SEQUENCE y", "CREATE SEQUENCE"),
    (
        "CREATE TABLE yt (a int DEFAULT nextval('y'))",
        "CREATE TABLE",
    ),
    ("DROP SEQUENCE y CASCADE", "DROP SEQUENCE"),
];
