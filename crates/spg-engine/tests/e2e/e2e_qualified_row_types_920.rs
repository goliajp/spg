//! 9.2.0 — a function signature naming a table's row type with its schema
//! (`fv(public.a)`, `RETURNS SETOF s1.t`): the call by a row of the table
//! found no function, a set of the type came back as its first column
//! alone, the signature read back with the schema PostgreSQL leaves out,
//! and DROP SCHEMA left such a function behind. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_schema_qualified_row_type_is_the_tables_own() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE a (id int PRIMARY KEY, v text)",
        "INSERT INTO a VALUES (1, 'p1'), (2, 'p2')",
        "CREATE FUNCTION fa2() RETURNS SETOF public.a LANGUAGE sql AS 'SELECT * FROM a ORDER BY id'",
        "CREATE FUNCTION fv2(public.a) RETURNS text LANGUAGE sql AS 'SELECT $1.v || ''?'''",
        "CREATE SCHEMA s1",
        "CREATE TABLE s1.t (k int, u text)",
        "INSERT INTO s1.t VALUES (5, 'u5')",
        "CREATE FUNCTION ft() RETURNS SETOF s1.t LANGUAGE sql AS 'SELECT * FROM s1.t'",
        "CREATE FUNCTION fu(s1.t) RETURNS text LANGUAGE sql AS 'SELECT $1.u'",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT fv2(x) FROM a x ORDER BY 1", "p1?\np2?"),
        ("SELECT * FROM fa2()", "1|p1\n2|p2"),
        (
            "SELECT pg_get_function_result('fa2'::regproc), pg_get_function_arguments('fv2'::regproc)",
            "SETOF a|a",
        ),
        ("SELECT * FROM ft()", "5|u5"),
        ("SELECT fu(t) FROM s1.t t", "u5"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let refused = e.execute("DROP SCHEMA s1").unwrap_err().to_string();
    assert!(
        refused.contains(
            "table s1.t depends on schema s1\nfunction ft() depends on type s1.t\n\
             function fu(s1.t) depends on type s1.t"
        ),
        "{refused}"
    );
    e.execute("DROP SCHEMA s1 CASCADE").unwrap();
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('ft', 'fu')"
        ),
        "0"
    );
}
