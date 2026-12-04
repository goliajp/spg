//! v7.37.21 (21.13-c) — `pg_catalog.pg_subscription` view.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<Value<'static>>> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows.into_iter().map(|r| r.values).collect()
}

#[test]
fn pg_subscription_has_pg_canonical_columns() {
    let mut e = Engine::new();
    let r = e
        .execute("SELECT * FROM pg_catalog.pg_subscription")
        .unwrap();
    let QueryResult::Rows { columns, .. } = r else {
        panic!("Rows");
    };
    let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    for must in [
        "oid",
        "subdbid",
        "subname",
        "subowner",
        "subenabled",
        "subconninfo",
        "subslotname",
        "subpublications",
        "subbinary",
        "substream",
        // 8.0.2 — the seven pg_dump asks for BY NAME, plus subskiplsn.
        //
        // It asks only when it believes the role is a superuser, which
        // it reads from the `is_superuser` ParameterStatus — one of the
        // ten this release added to the startup packet. So a dump that
        // had never issued the subscription query began issuing it, and
        // `column s.subsynccommit does not exist` took `pg_dump` to exit
        // 1 against a server it had dumped a release earlier. The list
        // above was "PG-canonical columns (subset)" and a subset is what
        // a tool reading a catalog does not get to have.
        "subskiplsn",
        "subtwophasestate",
        "subdisableonerr",
        "subpasswordrequired",
        "subrunasowner",
        "subfailover",
        "subsynccommit",
        "suborigin",
    ] {
        assert!(
            names.contains(&must),
            "pg_subscription missing column {must}, got {names:?}"
        );
    }
}

#[test]
fn pg_subscription_empty_when_no_subscriptions() {
    let mut e = Engine::new();
    let rs = rows(&mut e, "SELECT * FROM pg_catalog.pg_subscription");
    assert!(rs.is_empty(), "got {rs:?}");
}

#[test]
fn pg_subscription_subconninfo_is_the_connection_string_for_a_superuser() {
    // as on PostgreSQL: a superuser reads it, so pg_dump writes a working
    // CONNECTION; every other role is refused the column (see
    // e2e_column_grant_reads_920)
    let mut e = Engine::new();
    e.execute(
        "CREATE SUBSCRIPTION sub_a \
         CONNECTION 'host=upstream port=5432 user=postgres password=secret123' \
         PUBLICATION p_all WITH (copy_data = false)",
    )
    .unwrap_or_else(|err| panic!("CREATE SUBSCRIPTION: {err:?}"));
    let rs = rows(&mut e, "SELECT subconninfo FROM pg_catalog.pg_subscription");
    assert_eq!(rs.len(), 1);
    assert_eq!(
        rs[0][0],
        Value::text("host=upstream port=5432 user=postgres password=secret123")
    );
}
