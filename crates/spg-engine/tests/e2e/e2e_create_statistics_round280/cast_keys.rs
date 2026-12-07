use super::{Engine, err, lines};

#[test]
fn verified_scalar_casts_use_column_keys_and_dependencies() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int, b bigint, c smallint, d text COLLATE \"C\")",
        "CREATE STATISTICS s.bound (mcv) ON (spg.s.t.a::pg_catalog.int4::integer),              (CAST(t.b AS bigint)), (s.t.c::int2), (d::text) FROM s.t AS ignored",
        "CREATE STATISTICS ON (t.a::int),b FROM s.t",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxname,stxkeys::text,stxkind,stxexprs IS NULL,pg_get_statisticsobjdef(oid)              FROM pg_statistic_ext ORDER BY stxname",
        ),
        [
            "bound|1 2 3 4|{m}|true|CREATE STATISTICS s.bound (mcv) ON a, b, c, d FROM s.t",
            "t_expr_b_stat|1 2|{d,f,m}|true|CREATE STATISTICS s.t_expr_b_stat ON a, b FROM s.t",
        ]
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT refobjsubid,deptype FROM pg_depend              WHERE classid='pg_statistic_ext'::regclass AND refclassid='pg_class'::regclass                AND objid=(SELECT oid FROM pg_statistic_ext WHERE stxname='bound') ORDER BY refobjsubid",
        ),
        ["1|a", "2|a", "3|a", "4|a"]
    );
}

#[test]
fn cast_keys_keep_column_diagnostics() {
    let mut e = super::fixture();
    e.execute("CREATE STATISTICS existing ON a,b FROM stt")
        .unwrap();
    assert_eq!(
        err(&mut e, "CREATE STATISTICS duplicate ON (a::int),a FROM stt"),
        "duplicate column name in statistics definition"
    );
    assert_eq!(
        err(&mut e, "CREATE STATISTICS solo ON (a::int) FROM stt"),
        "extended statistics require at least 2 columns"
    );
    assert!(
        err(
            &mut e,
            "CREATE STATISTICS IF NOT EXISTS existing ON (missing::int),a FROM stt"
        )
        .contains("column \"missing\" does not exist")
    );
    e.execute("CREATE STATISTICS IF NOT EXISTS existing ON (a::int),a FROM stt")
        .unwrap();
    assert_eq!(
        e.take_notices()[0].message,
        "statistics object \"existing\" already exists, skipping"
    );
}

#[test]
fn changing_types_collations_or_domains_does_not_create_plain_keys() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA alt",
        "CREATE DOMAIN alt.pos AS int CHECK (VALUE > 0)",
        "CREATE DOMAIN alt.int4 AS int CHECK (VALUE > 0)",
        "CREATE TABLE t (a int, b int, d alt.pos, v varchar(9), s text)",
        "SET search_path TO alt, pg_catalog, public",
        "CREATE STATISTICS builtin ON (a::pg_catalog.int4), b FROM t",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    for expr in [
        "a::int8",
        "a::int8::int",
        "a::int4",
        "d::int",
        "v::text",
        "v::varchar(3)",
        "s COLLATE \"C\"",
        "a::\"integer\"",
    ] {
        let sql = format!("CREATE STATISTICS rejected ON ({expr}),b FROM t");
        assert!(
            err(&mut e, &sql).contains("supports only plain column keys"),
            "{sql}"
        );
    }
    assert_eq!(
        lines(&mut e, "SELECT stxname FROM pg_statistic_ext"),
        ["builtin"]
    );
}
