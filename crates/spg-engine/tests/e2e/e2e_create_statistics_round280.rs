//! v7.39 (round 280) — CREATE / DROP STATISTICS as a real catalog
//! object.
//!
//! Both were consumed by the CREATE-noise and DROP-noise arms, so a
//! pg_dump that declares extended statistics restored silently without
//! them and `pg_statistic_ext` showed nothing. The planner still does
//! not consult them — recording the object is what makes the restore
//! and the reflection honest.
//!
//! Every expectation was read off live PG 18.4.

use spg_engine::{Engine, EngineError, QueryResult};

fn lines(e: &mut Engine, sql: &str) -> Vec<String> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows from {sql}");
    };
    rows.into_iter()
        .map(|row| {
            row.values
                .iter()
                .map(|v| spg_engine::eval::value_to_text(v))
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

fn err(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(v) => panic!("{sql}: expected an error, got {v:?}"),
        Err(x) => format!("{x}").replace("unsupported: ", ""),
    }
}

fn fixture() -> Engine {
    let mut e = Engine::new();
    e.execute("CREATE TABLE stt (a int, b int, c text)")
        .unwrap();
    e
}

#[test]
fn an_object_is_recorded_and_reflected() {
    let mut e = fixture();
    e.execute("CREATE STATISTICS s1 ON a, b FROM stt").unwrap();
    e.execute("CREATE STATISTICS s2 (ndistinct) ON a, c FROM stt")
        .unwrap();
    // PG's default kind set is all three (d ndistinct, f dependencies,
    // m mcv); naming one narrows it.
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxname, stxkind FROM pg_statistic_ext ORDER BY stxname",
        ),
        vec!["s1|{d,f,m}", "s2|{d}"],
    );
}

#[test]
fn the_duplicate_and_missing_wordings_are_pgs() {
    let mut e = fixture();
    e.execute("CREATE STATISTICS s1 ON a, b FROM stt").unwrap();
    assert_eq!(
        err(&mut e, "CREATE STATISTICS s1 ON a, b FROM stt"),
        "statistics object \"s1\" already exists",
    );
    // IF NOT EXISTS skips instead.
    e.execute("CREATE STATISTICS IF NOT EXISTS s1 ON a, b FROM stt")
        .unwrap();
    assert_eq!(
        err(&mut e, "DROP STATISTICS nosuch"),
        "statistics object \"nosuch\" does not exist",
    );
    e.execute("DROP STATISTICS IF EXISTS nosuch").unwrap();
}

#[test]
fn create_statistics_if_not_exists_requires_a_name() {
    let mut e = fixture();
    assert!(matches!(
        e.execute("CREATE STATISTICS IF NOT EXISTS ON a, b FROM stt"),
        Err(EngineError::Parse(_))
    ));
    assert_eq!(
        lines(&mut e, "SELECT count(*) FROM pg_statistic_ext"),
        ["0"]
    );
    e.execute("CREATE STATISTICS ON a, b FROM stt").unwrap();
    e.execute("CREATE STATISTICS (ndistinct) ON a, b FROM stt")
        .unwrap();
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxname, stxkind FROM pg_statistic_ext ORDER BY stxname",
        ),
        ["stt_a_b_stat|{d,f,m}", "stt_a_b_stat1|{d}"],
    );
}

#[test]
fn create_statistics_checks_the_named_duplicate_first() {
    let mut e = fixture();
    e.execute("CREATE STATISTICS s1 ON a, b FROM stt").unwrap();
    for definition in ["ON missing, a", "(invalid_kind) ON a, b", "ON a"] {
        let sql = format!("CREATE STATISTICS IF NOT EXISTS s1 {definition} FROM stt");
        e.execute(&sql).unwrap();
        let notices = e.take_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(
            notices[0].message,
            "statistics object \"s1\" already exists, skipping"
        );
    }
    assert_eq!(
        err(&mut e, "CREATE STATISTICS s1 ON missing, a FROM stt"),
        "statistics object \"s1\" already exists",
    );
    assert!(
        err(
            &mut e,
            "CREATE STATISTICS IF NOT EXISTS s1 ON a, b FROM absent"
        )
        .contains("absent")
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxkeys::text, stxkind FROM pg_statistic_ext",
        ),
        ["1 2|{d,f,m}"],
    );
}

#[test]
fn create_statistics_parentheses_keep_plain_column_keys() {
    let mut e = fixture();
    e.execute("ALTER TABLE stt ADD COLUMN \"D\" int").unwrap();
    e.execute("CREATE STATISTICS s1 (mcv) ON (\"D\"), ((b)), a FROM stt")
        .unwrap();
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxkeys::text, stxkind, stxexprs IS NULL, \
             pg_get_statisticsobjdef(oid) FROM pg_statistic_ext",
        ),
        ["1 2 4|{m}|true|CREATE STATISTICS public.s1 (mcv) ON a, b, \"D\" FROM stt"],
    );
    assert_eq!(
        err(&mut e, "CREATE STATISTICS repeated ON a, (a) FROM stt"),
        "duplicate column name in statistics definition",
    );
    assert_eq!(
        err(&mut e, "CREATE STATISTICS solo ON (a) FROM stt"),
        "extended statistics require at least 2 columns",
    );
    assert!(matches!(
        e.execute("CREATE STATISTICS computed ON a, (a+1) FROM stt"),
        Err(EngineError::Parse(_))
    ));
    assert_eq!(
        lines(&mut e, "SELECT count(*) FROM pg_statistic_ext"),
        ["1"]
    );
}

#[test]
fn fewer_than_two_columns_is_rejected() {
    let mut e = fixture();
    assert_eq!(
        err(&mut e, "CREATE STATISTICS s3 ON a FROM stt"),
        "extended statistics require at least 2 columns",
    );
}

#[test]
fn drop_removes_it() {
    let mut e = fixture();
    e.execute("CREATE STATISTICS s1 ON a, b FROM stt").unwrap();
    e.execute("CREATE STATISTICS s2 ON b, c FROM stt").unwrap();
    e.execute("DROP STATISTICS s2").unwrap();
    assert_eq!(
        lines(&mut e, "SELECT count(*) FROM pg_statistic_ext"),
        vec!["1"],
    );
}

#[test]
fn the_object_survives_a_catalog_round_trip() {
    // FILE_VERSION 76 -> 77 adds the block; this is the check that the
    // bump actually carries the object, and that an image written with
    // it reads back identically.
    let mut e = fixture();
    e.execute("CREATE STATISTICS s1 (ndistinct, mcv) ON a, b FROM stt")
        .unwrap();
    let bytes = e.catalog().serialize();
    let mut restored = Engine::restore_envelope(&bytes).expect("reload");
    assert_eq!(
        lines(
            &mut restored,
            "SELECT stxname, stxkind FROM pg_statistic_ext ORDER BY stxname",
        ),
        vec!["s1|{d,m}"],
    );
}

#[test]
fn qualified_statistics_keys_bind_to_the_resolved_table() {
    let mut e = fixture();
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.stt (a int, b int)",
        "CREATE TABLE s.\"Dot.T\" (\"Dot.A\" int, b int)",
        "SET search_path TO s, public",
        "CREATE STATISTICS ON (spg.s.stt.b), ((stt.a)) FROM stt AS ignored(a1,b1)",
        "CREATE STATISTICS exact_public ON (public.stt.a), b FROM public.stt",
        "CREATE STATISTICS quoted ON (s.\"Dot.T\".\"Dot.A\"), b FROM s.\"Dot.T\"",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxname, stxkeys, stxexprs IS NULL, pg_get_statisticsobjdef(oid)              FROM pg_statistic_ext ORDER BY stxname",
        ),
        [
            "exact_public|1 2|true|CREATE STATISTICS s.exact_public ON a, b FROM public.stt",
            "quoted|1 2|true|CREATE STATISTICS s.quoted ON \"Dot.A\", b FROM \"Dot.T\"",
            "stt_expr_expr_stat|1 2|true|CREATE STATISTICS s.stt_expr_expr_stat ON a, b FROM stt",
        ],
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT s.stxname, d.refobjsubid, d.deptype              FROM pg_depend d JOIN pg_statistic_ext s ON s.oid=d.objid              WHERE d.classid='pg_statistic_ext'::regclass                AND d.refclassid='pg_class'::regclass ORDER BY 1, 2, 3",
        ),
        [
            "exact_public|1|a",
            "exact_public|2|a",
            "quoted|1|a",
            "quoted|2|a",
            "stt_expr_expr_stat|1|a",
            "stt_expr_expr_stat|2|a",
        ],
    );
}

#[test]
fn qualified_statistics_keys_reject_unbound_columns_even_for_duplicates() {
    let mut e = fixture();
    e.execute("CREATE SCHEMA s").unwrap();
    e.execute("CREATE TABLE s.stt (a int, b int)").unwrap();
    e.execute("CREATE STATISTICS s1 ON a, b FROM stt").unwrap();
    for (body, code, text) in [
        (
            "ON stt.a, b FROM stt",
            "42601",
            "syntax error at or near \",\"",
        ),
        (
            "ON (s.stt.a), b FROM stt",
            "42P01",
            "invalid reference to FROM-clause entry for table \"stt\"",
        ),
        (
            "ON (alias.a), b FROM stt AS alias",
            "42P01",
            "missing FROM-clause entry for table \"alias\"",
        ),
        (
            "ON (other.public.stt.a), b FROM stt",
            "0A000",
            "cross-database references are not implemented",
        ),
        (
            "ON (stt.missing), b FROM stt",
            "42703",
            "column stt.missing does not exist",
        ),
        (
            "ON (stt.ctid), b FROM stt",
            "0A000",
            "statistics creation on system columns is not supported",
        ),
    ] {
        let sql = format!("CREATE STATISTICS IF NOT EXISTS s1 {body}");
        let error = e.execute(&sql).unwrap_err();
        let (actual_code, message) = spg_engine::sqlstate::error_to_wire(&error);
        assert_eq!(actual_code, code, "{sql}: {message}");
        let message = message.strip_prefix("parse: ").unwrap_or(&message);
        assert!(message.starts_with(text), "{sql}: {message}");
    }
    assert_eq!(
        err(&mut e, "CREATE STATISTICS duplicate ON a, (stt.a) FROM stt"),
        "duplicate column name in statistics definition"
    );
    assert_eq!(
        lines(&mut e, "SELECT count(*) FROM pg_statistic_ext"),
        ["1"]
    );
}
