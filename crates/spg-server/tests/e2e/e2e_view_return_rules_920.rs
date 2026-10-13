//! 9.2.0 — every view and materialized view has its `_RETURN` rule in
//! `pg_rewrite`, and the rule, not the view, carries the view's
//! dependencies in `pg_depend`: one row per column the body reads, or one
//! for the relation when it reads none of its columns. SPG listed no such
//! rule and hung a whole-table edge on the view itself, so the common
//! "which views depend on this table" query (pg_depend joined to
//! pg_rewrite) found nothing. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_view_has_its_return_rule() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int, c int)",
        "CREATE TABLE u (a int, k int)",
        "CREATE VIEW vw AS SELECT a FROM t WHERE a > 0",
        "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS x",
        "CREATE RULE rl AS ON UPDATE TO u DO INSTEAD NOTHING",
        "CREATE VIEW w1 AS SELECT count(*) FROM t",
        "CREATE VIEW w2 AS SELECT t.a FROM t JOIN u ON t.b = u.k",
        "CREATE VIEW w4 AS SELECT a FROM t UNION SELECT k FROM u",
        "CREATE VIEW w5 AS SELECT (SELECT max(k) FROM u) AS m, x.c FROM (SELECT c FROM t) x",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT rulename, ev_class::regclass, ev_type, ev_enabled, is_instead, ev_qual FROM pg_rewrite WHERE ev_class IN ('u'::regclass, 'vw'::regclass, 'mv'::regclass) ORDER BY 1, 2",
            "_RETURN|vw|1|O|t|<>\n_RETURN|mv|1|O|t|<>\nrl|u|2|O|t|<>\n",
        ),
        (
            "SELECT pg_get_ruledef(oid) FROM pg_rewrite WHERE ev_class = 'vw'::regclass",
            "CREATE RULE \"_RETURN\" AS\n    ON SELECT TO public.vw DO INSTEAD  SELECT a\n   FROM t\n  WHERE (a > 0);\n",
        ),
        (
            "SELECT pg_get_ruledef(oid, true) FROM pg_rewrite WHERE ev_class = 'mv'::regclass",
            "CREATE RULE \"_RETURN\" AS\n    ON SELECT TO mv DO INSTEAD  SELECT 1 AS x;\n",
        ),
        (
            "SELECT pg_describe_object('pg_rewrite'::regclass, oid, 0), (pg_identify_object('pg_rewrite'::regclass, oid, 0)).identity FROM pg_rewrite WHERE ev_class = 'vw'::regclass",
            "rule _RETURN on view vw|\"_RETURN\" on public.vw\n",
        ),
        (
            "SELECT count(*) FROM pg_rules WHERE rulename = '_RETURN'",
            "0\n",
        ),
        (
            "SELECT (SELECT ev_class::regclass::text FROM pg_rewrite WHERE oid = objid), refobjid::regclass, refobjsubid, deptype FROM pg_depend WHERE classid = 'pg_rewrite'::regclass AND objid IN (SELECT oid FROM pg_rewrite WHERE rulename = '_RETURN' AND ev_class >= 16384) ORDER BY 1, 2, 3, 4",
            "mv|mv|0|i\nvw|t|1|n\nvw|vw|0|i\nw1|t|0|n\nw1|w1|0|i\nw2|t|1|n\nw2|t|2|n\nw2|u|2|n\nw2|w2|0|i\nw4|t|1|n\nw4|u|2|n\nw4|w4|0|i\nw5|t|3|n\nw5|u|2|n\nw5|w5|0|i\n",
        ),
        (
            "SELECT DISTINCT dv.relname FROM pg_depend d JOIN pg_rewrite r ON d.objid = r.oid JOIN pg_class dv ON r.ev_class = dv.oid WHERE d.refobjid = 'u'::regclass AND dv.relname <> 'u' ORDER BY 1",
            "w2\nw4\nw5\n",
        ),
        (
            "SELECT count(*) FROM pg_depend WHERE classid = 'pg_class'::regclass AND refclassid = 'pg_class'::regclass AND objid = 'vw'::regclass",
            "0\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "DROP VIEW vw");
    assert_eq!(
        rows(
            &mut s,
            "SELECT count(*) FROM pg_rewrite WHERE rulename = '_RETURN' AND ev_class >= 16384"
        ),
        "5\n"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A description writes an object's own name as it is; an identity quotes
/// it.
#[test]
fn a_description_writes_names_unquoted() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA \"S\"",
        "CREATE ROLE \"R\"",
        "CREATE TABLE \"T\" (\"A\" int DEFAULT 1)",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE TRIGGER \"TG\" BEFORE INSERT ON \"T\" FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE RULE \"RL\" AS ON UPDATE TO \"T\" DO INSTEAD NOTHING",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_describe_object('pg_trigger'::regclass, oid, 0), (pg_identify_object('pg_trigger'::regclass, oid, 0)).identity FROM pg_trigger WHERE tgname = 'TG'",
            "trigger TG on table \"T\"|\"TG\" on public.\"T\"\n",
        ),
        (
            "SELECT pg_describe_object('pg_rewrite'::regclass, oid, 0), (pg_identify_object('pg_rewrite'::regclass, oid, 0)).identity FROM pg_rewrite WHERE rulename = 'RL'",
            "rule RL on table \"T\"|\"RL\" on public.\"T\"\n",
        ),
        (
            "SELECT pg_describe_object('pg_attrdef'::regclass, oid, 0), (pg_identify_object('pg_attrdef'::regclass, oid, 0)).identity FROM pg_attrdef WHERE adrelid = '\"T\"'::regclass",
            "default value for column A of table \"T\"|for public.\"T\".\"A\"\n",
        ),
        (
            "SELECT pg_describe_object('pg_namespace'::regclass, '\"S\"'::regnamespace, 0), pg_describe_object('pg_authid'::regclass, '\"R\"'::regrole, 0)",
            "schema S|role R\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
