//! v7.37.18 (18.7-18.15) — accept-and-no-op for the ALTER TABLE
//! subjects that pg_dump emits but SPG treats as N/A under its
//! single-tenant / single-owner / no-tablespace model. These all
//! need to parse without error so a PG dump can round-trip
//! through `psql` against SPG.

use spg_engine::Engine;

fn fresh() -> Engine {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT NOT NULL, name TEXT)")
        .unwrap();
    e
}

#[test]
fn alter_table_owner_to_accepted() {
    let mut e = fresh();
    e.execute("ALTER TABLE t OWNER TO postgres").unwrap();
}

#[test]
fn alter_table_set_schema_accepted() {
    let mut e = fresh();
    e.execute("ALTER TABLE t SET SCHEMA public").unwrap();
}

#[test]
fn alter_table_set_tablespace_accepted() {
    let mut e = fresh();
    e.execute("ALTER TABLE t SET TABLESPACE pg_default")
        .unwrap();
}

#[test]
fn alter_table_set_logged_unlogged_accepted() {
    let mut e = fresh();
    e.execute("ALTER TABLE t SET LOGGED").unwrap();
    e.execute("ALTER TABLE t SET UNLOGGED").unwrap();
}

#[test]
fn alter_table_set_storage_parameters_accepted() {
    let mut e = fresh();
    e.execute("ALTER TABLE t SET (fillfactor = 70)").unwrap();
}

#[test]
fn alter_table_set_replica_identity_accepted() {
    let mut e = fresh();
    e.execute("ALTER TABLE t SET REPLICA IDENTITY FULL")
        .unwrap();
    e.execute("ALTER TABLE t SET REPLICA IDENTITY DEFAULT")
        .unwrap();
}

#[test]
fn alter_table_inherit_no_inherit_accepted() {
    let mut e = fresh();
    e.execute("CREATE TABLE parent (id INT)").unwrap();
    e.execute("ALTER TABLE t INHERIT parent").unwrap();
    e.execute("ALTER TABLE t NO INHERIT parent").unwrap();
}

#[test]
fn alter_table_cluster_on_accepted() {
    let mut e = fresh();
    e.execute("CREATE INDEX ix_t_id ON t(id)").unwrap();
    e.execute("ALTER TABLE t CLUSTER ON ix_t_id").unwrap();
    e.execute("ALTER TABLE t SET WITHOUT CLUSTER").unwrap();
}

/// v7.39 (round 652) — this used to assert that validating a constraint
/// that does not exist SUCCEEDS, under the name `..._accepted`. PG errors,
/// and SPG now does too. The test was the F31 shape: it pinned a gap as a
/// rule, so closing the gap is what made it red.
#[test]
fn alter_table_validate_constraint_rejects_an_unknown_name() {
    let mut e = fresh();
    let err = e
        .execute("ALTER TABLE t VALIDATE CONSTRAINT some_fk")
        .expect_err("PG: constraint \"some_fk\" of relation \"t\" does not exist");
    assert!(
        format!("{err}").contains("constraint \"some_fk\" of relation \"t\" does not exist"),
        "{err}"
    );
}

/// Same shape, measured the same way: OWNER TO and CLUSTER ON swallowed
/// the whole statement, so a name that does not exist passed silently.
/// SPG stays single-owner and unclustered — only the refusal is new.
#[test]
fn alter_table_owner_and_cluster_reject_unknown_names() {
    let mut e = fresh();
    let err = e
        .execute("ALTER TABLE t OWNER TO nonexistent_role")
        .expect_err("PG: role \"nonexistent_role\" does not exist");
    assert!(
        format!("{err}").contains("role \"nonexistent_role\" does not exist"),
        "{err}"
    );

    let err = e
        .execute("ALTER TABLE t CLUSTER ON no_such_index")
        .expect_err("PG: index \"no_such_index\" for table \"t\" does not exist");
    assert!(
        format!("{err}").contains("index \"no_such_index\" for table \"t\" does not exist"),
        "{err}"
    );

    // A role and an index that DO exist stay no-ops, as before.
    e.execute("CREATE USER u1").unwrap();
    e.execute("ALTER TABLE t OWNER TO u1").unwrap();
    e.execute("CREATE INDEX ix_t_id ON t(id)").unwrap();
    e.execute("ALTER TABLE t CLUSTER ON ix_t_id").unwrap();
}

/// PG names the parent first. SPG had the two relations the other way
/// round, so a client matching on the message blamed the wrong one.
#[test]
fn alter_table_no_inherit_names_the_parent_first() {
    let mut e = fresh();
    e.execute("CREATE TABLE parent (id INT)").unwrap();
    let err = e
        .execute("ALTER TABLE t NO INHERIT parent")
        .expect_err("PG: relation \"parent\" is not a parent of relation \"t\"");
    assert!(
        format!("{err}").contains("relation \"parent\" is not a parent of relation \"t\""),
        "{err}"
    );
}

#[test]
fn alter_table_access_method_keeps_heap_and_rows() {
    use spg_engine::QueryResult;
    use spg_storage::Value;

    let mut e = fresh();
    e.execute("INSERT INTO t VALUES (1, 'before')").unwrap();
    e.execute("ALTER TABLE t SET ACCESS METHOD heap, ADD COLUMN n int DEFAULT 7")
        .unwrap();
    e.execute("ALTER TABLE t SET ACCESS METHOD DEFAULT")
        .unwrap();
    let QueryResult::Rows { rows, .. } = e.execute("SELECT id, name, n FROM t").unwrap() else {
        panic!("expected table rows");
    };
    assert_eq!(
        rows[0].values,
        [Value::Int(1), Value::text("before"), Value::Int(7)]
    );

    let QueryResult::Rows { rows, .. } = e
        .execute("SELECT a.amname FROM pg_class c JOIN pg_am a ON a.oid = c.relam WHERE c.oid = 't'::regclass")
        .unwrap()
    else {
        panic!("expected access method");
    };
    assert_eq!(rows[0].values, [Value::text("heap")]);
}

#[test]
fn alter_table_access_method_reports_unknown_and_index_methods() {
    use spg_engine::EngineError;

    let mut e = fresh();
    for (name, expected) in [
        ("nonexistent_method", "42704"),
        ("btree", "55000"),
        ("\"HEAP\"", "42704"),
    ] {
        let err = e
            .execute(&format!("ALTER TABLE t SET ACCESS METHOD {name}"))
            .unwrap_err();
        assert!(
            matches!(&err, EngineError::Raised { sqlstate, .. } if sqlstate == expected),
            "{err:?}"
        );
    }
    e.execute("ALTER TABLE IF EXISTS missing SET ACCESS METHOD nonexistent_method")
        .unwrap();
}

fn table_indexes(e: &mut Engine, schema: &str) -> Vec<String> {
    let spg_engine::QueryResult::Rows { rows, .. } = e
        .execute(&format!(
            "SELECT indexname FROM pg_indexes WHERE schemaname = '{schema}' ORDER BY indexname"
        ))
        .unwrap()
    else {
        panic!("expected index names");
    };
    rows.into_iter()
        .map(|r| match &r.values[0] {
            spg_storage::Value::Text(name) => name.to_string(),
            other => panic!("expected an index name, got {other:?}"),
        })
        .collect()
}

#[test]
fn drop_index_list_is_atomic_and_transactional() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA ddl_case",
        "CREATE TABLE ddl_case.t (id int PRIMARY KEY, n int)",
        "CREATE INDEX a ON ddl_case.t (n)",
        "CREATE INDEX b ON ddl_case.t (id, n)",
    ] {
        e.execute(sql).unwrap();
    }
    assert!(
        e.execute("DROP INDEX ddl_case.a, ddl_case.missing")
            .is_err()
    );
    assert_eq!(table_indexes(&mut e, "ddl_case"), ["a", "b", "t_pkey"]);
    let err = e
        .execute("DROP INDEX ddl_case.a, ddl_case.t_pkey CASCADE")
        .unwrap_err();
    assert!(matches!(err, spg_engine::EngineError::Raised { sqlstate, .. } if sqlstate == "2BP01"));
    assert_eq!(table_indexes(&mut e, "ddl_case"), ["a", "b", "t_pkey"]);

    e.execute("BEGIN").unwrap();
    e.execute("DROP INDEX ddl_case.a, ddl_case.b").unwrap();
    assert_eq!(table_indexes(&mut e, "ddl_case"), ["t_pkey"]);
    e.execute("ROLLBACK").unwrap();
    assert_eq!(table_indexes(&mut e, "ddl_case"), ["a", "b", "t_pkey"]);

    e.execute("DROP INDEX IF EXISTS ddl_case.a, ddl_case.missing, ddl_case.b RESTRICT")
        .unwrap();
    assert_eq!(table_indexes(&mut e, "ddl_case"), ["t_pkey"]);
}

#[test]
fn drop_index_list_uses_search_path_and_explicit_public() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA ddl_case",
        "CREATE TABLE ddl_case.t (id int)",
        "CREATE TABLE public.t (id int)",
        "CREATE INDEX first ON ddl_case.t (id)",
        "CREATE INDEX second ON ddl_case.t (id)",
        "CREATE INDEX first ON public.t (id)",
        "CREATE INDEX second ON public.t (id)",
        "SET search_path TO ddl_case, public",
    ] {
        e.execute(sql).unwrap();
    }
    e.execute("DROP INDEX first, public.second, first").unwrap();
    assert_eq!(table_indexes(&mut e, "ddl_case"), ["second"]);
    assert_eq!(table_indexes(&mut e, "public"), ["first"]);
}

#[test]
fn drop_index_list_preserves_indexes_required_by_foreign_keys() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE r54_parent (id int, value int)",
        "CREATE INDEX r54_plain ON r54_parent (value)",
        "CREATE UNIQUE INDEX r54_unique ON r54_parent (id)",
        "CREATE TABLE r54_child (id int REFERENCES r54_parent(id))",
    ] {
        e.execute(sql).unwrap();
    }
    for suffix in ["", " CASCADE"] {
        let error = e
            .execute(&format!("DROP INDEX r54_plain, r54_unique{suffix}"))
            .unwrap_err();
        assert!(error.to_string().contains(if suffix.is_empty() {
            "other objects depend on it"
        } else {
            "cascading from an index list to foreign keys is not supported"
        }));
        assert_eq!(table_indexes(&mut e, "public"), ["r54_plain", "r54_unique"]);
    }
}
