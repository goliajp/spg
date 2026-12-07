use spg_engine::{Engine, QueryResult, sqlstate::error_to_wire};
use spg_storage::Value;

fn scalar(e: &mut Engine, sql: &str) -> Value<'static> {
    let QueryResult::Rows { mut rows, .. } = e.execute(sql).unwrap() else {
        panic!("expected rows from {sql}");
    };
    assert_eq!(rows.len(), 1);
    rows.pop().unwrap().values.remove(0)
}

#[test]
fn create_schema_builds_multiple_tables_and_binds_their_names() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE public.parent (id int PRIMARY KEY)")
        .unwrap();
    e.execute("SET search_path TO public").unwrap();
    e.execute(
        "CREATE SCHEMA \"New Schema\"
            CREATE TABLE parent (id int PRIMARY KEY)
            CREATE TABLE \"New Schema\".\"Child\" (id int REFERENCES parent)",
    )
    .unwrap();
    e.execute("INSERT INTO \"New Schema\".parent VALUES (42)")
        .unwrap();
    e.execute("INSERT INTO \"New Schema\".\"Child\" VALUES (42)")
        .unwrap();
    assert_eq!(
        scalar(&mut e, "SELECT id FROM \"New Schema\".\"Child\""),
        Value::Int(42)
    );
    assert_eq!(
        scalar(&mut e, "SELECT count(*) FROM parent"),
        Value::BigInt(0)
    );
    assert_eq!(scalar(&mut e, "SHOW search_path"), Value::text("public"));
}

#[test]
fn create_schema_discards_earlier_tables_if_a_later_table_fails() {
    let mut e = Engine::new();
    for (sql, state) in [
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE TABLE t (other int)",
            "42P07",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE TABLE public.t (other int)",
            "42P15",
        ),
    ] {
        assert_eq!(error_to_wire(&e.execute(sql).unwrap_err()).0, state);
        assert_eq!(
            scalar(
                &mut e,
                "SELECT count(*) FROM pg_namespace WHERE nspname = 'gone'"
            ),
            Value::BigInt(0)
        );
        assert_eq!(
            scalar(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 't'"),
            Value::BigInt(0)
        );
    }
}

#[test]
fn create_schema_tables_roll_back_with_the_transaction() {
    let mut e = Engine::new();
    e.execute("BEGIN").unwrap();
    e.execute("CREATE SCHEMA gone CREATE TABLE t (id int PRIMARY KEY)")
        .unwrap();
    e.execute("INSERT INTO gone.t VALUES (7)").unwrap();
    assert_eq!(scalar(&mut e, "SELECT id FROM gone.t"), Value::Int(7));
    e.execute("ROLLBACK").unwrap();
    assert_eq!(
        scalar(
            &mut e,
            "SELECT count(*) FROM pg_namespace WHERE nspname = 'gone'"
        ),
        Value::BigInt(0)
    );
}

#[test]
fn create_schema_rejects_invalid_and_unsupported_schema_elements() {
    let mut e = Engine::new();
    for (sql, state) in [
        (
            "CREATE SCHEMA IF NOT EXISTS gone CREATE TABLE t (id int)",
            "0A000",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE TEMP TABLE x (id int)",
            "42P16",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t (id int) CREATE OR REPLACE VIEW v AS SELECT id FROM t",
            "42601",
        ),
        (
            "CREATE SCHEMA gone CREATE TABLE t AS SELECT 1 AS id",
            "42601",
        ),
    ] {
        assert_eq!(error_to_wire(&e.execute(sql).unwrap_err()).0, state);
        assert_eq!(
            scalar(
                &mut e,
                "SELECT count(*) FROM pg_namespace WHERE nspname = 'gone'"
            ),
            Value::BigInt(0)
        );
    }
}

#[test]
fn create_schema_orders_and_binds_views_and_indexes() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE public.items (wrong text)").unwrap();
    e.execute("SET search_path TO public").unwrap();
    e.execute(
        "CREATE SCHEMA library
            CREATE INDEX items_idx ON items (id)
            CREATE VIEW library.books AS SELECT id FROM items
            CREATE TABLE items (id int)
            CREATE VIEW second AS SELECT id FROM books",
    )
    .unwrap();
    e.execute("INSERT INTO library.items VALUES (7)").unwrap();
    assert_eq!(
        scalar(&mut e, "SELECT id FROM library.second"),
        Value::Int(7)
    );
    assert_eq!(
        scalar(
            &mut e,
            "SELECT tablename FROM pg_indexes
              WHERE schemaname = 'library' AND indexname = 'items_idx'",
        ),
        Value::text("items")
    );
    assert_eq!(scalar(&mut e, "SHOW search_path"), Value::text("public"));
}

#[test]
fn create_schema_discards_views_and_indexes_at_a_savepoint() {
    let mut e = Engine::new();
    e.execute("BEGIN").unwrap();
    e.execute("SAVEPOINT before_schema").unwrap();
    e.execute(
        "CREATE SCHEMA library
            CREATE TABLE items (id int)
            CREATE VIEW books AS SELECT id FROM items
            CREATE INDEX items_idx ON library.items (id)",
    )
    .unwrap();
    e.execute("INSERT INTO library.items VALUES (7)").unwrap();
    assert_eq!(
        scalar(&mut e, "SELECT id FROM library.books"),
        Value::Int(7)
    );
    e.execute("ROLLBACK TO before_schema").unwrap();
    e.execute("COMMIT").unwrap();
    assert_schema_absent(&mut e);
}

#[test]
fn create_schema_discards_all_elements_on_failure() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE public.items (id int)").unwrap();
    for (sql, state) in [
        (
            "CREATE SCHEMA library CREATE TABLE items(id int)
               CREATE VIEW books AS SELECT id FROM items CREATE INDEX bad ON items(missing)",
            "42703",
        ),
        (
            "CREATE SCHEMA library CREATE VIEW first AS SELECT * FROM second
               CREATE VIEW second AS SELECT 1 AS id",
            "42P01",
        ),
        (
            "CREATE SCHEMA library CREATE INDEX items_idx ON public.items(id)",
            "42P15",
        ),
        (
            "CREATE SCHEMA library CREATE VIEW public.books AS SELECT id FROM public.items",
            "42P15",
        ),
        (
            "CREATE SCHEMA IF NOT EXISTS library CREATE VIEW books AS SELECT 1",
            "0A000",
        ),
        (
            "CREATE SCHEMA library CREATE TEMP VIEW books AS SELECT 1",
            "42P16",
        ),
        (
            "CREATE SCHEMA library CREATE TABLE items(id int)
               CREATE INDEX CONCURRENTLY items_idx ON items(id)",
            "25001",
        ),
    ] {
        assert_eq!(
            error_to_wire(&e.execute(sql).unwrap_err()).0,
            state,
            "{sql}"
        );
        assert_schema_absent(&mut e);
    }
}

fn assert_schema_absent(e: &mut Engine) {
    assert_eq!(
        scalar(
            e,
            "SELECT count(*) FROM pg_namespace WHERE nspname = 'library'"
        ),
        Value::BigInt(0)
    );
    assert_eq!(
        scalar(
            e,
            "SELECT count(*) FROM pg_class WHERE relname IN ('books', 'items_idx', 'bad')",
        ),
        Value::BigInt(0)
    );
}

#[test]
fn create_schema_inherits_from_the_parent_in_the_new_schema() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE public.parent (wrong text)")
        .unwrap();
    e.execute("SET search_path TO public").unwrap();
    e.execute(
        "CREATE SCHEMA family
            CREATE VIEW all_rows AS SELECT id FROM parent
            CREATE TABLE parent (id int NOT NULL)
            CREATE TABLE child (note text) INHERITS (parent)
            CREATE INDEX child_note ON child (note)",
    )
    .unwrap();
    e.execute("INSERT INTO family.parent VALUES (1)").unwrap();
    e.execute("INSERT INTO family.child VALUES (2, 'child')")
        .unwrap();
    assert_eq!(
        scalar(&mut e, "SELECT sum(id) FROM family.all_rows"),
        Value::BigInt(3)
    );
    assert_eq!(
        scalar(
            &mut e,
            "SELECT count(*) FROM pg_inherits
             WHERE inhrelid = 'family.child'::regclass
               AND inhparent = 'family.parent'::regclass",
        ),
        Value::BigInt(1)
    );
    assert_eq!(scalar(&mut e, "SHOW search_path"), Value::text("public"));
}

#[test]
fn create_schema_builds_a_partition_tree_and_routes_rows() {
    let mut e = Engine::new();
    e.execute(
        "CREATE SCHEMA buckets
           CREATE TABLE items (id int, label text) PARTITION BY RANGE (id)
           CREATE TABLE low PARTITION OF buckets.items FOR VALUES FROM (0) TO (10)
           CREATE TABLE rest PARTITION OF items DEFAULT
           CREATE INDEX item_label ON items (label)",
    )
    .unwrap();
    e.execute("INSERT INTO buckets.items VALUES (7, 'low'), (21, 'rest')")
        .unwrap();
    assert_eq!(
        scalar(&mut e, "SELECT id FROM ONLY buckets.low"),
        Value::Int(7)
    );
    assert_eq!(
        scalar(&mut e, "SELECT id FROM ONLY buckets.rest"),
        Value::Int(21)
    );
    assert_eq!(
        scalar(
            &mut e,
            "SELECT count(*) FROM pg_inherits
             WHERE inhparent = 'buckets.items'::regclass",
        ),
        Value::BigInt(2)
    );
}

#[test]
fn create_schema_unlinks_partition_if_a_later_child_fails() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE items (id int) PARTITION BY RANGE (id)")
        .unwrap();
    e.execute("CREATE TABLE rest PARTITION OF items DEFAULT")
        .unwrap();
    let error = e
        .execute(
            "CREATE SCHEMA gone
               CREATE TABLE low PARTITION OF public.items FOR VALUES FROM (0) TO (10)
               CREATE TABLE missing_child () INHERITS (missing_parent)",
        )
        .unwrap_err();
    assert_eq!(error_to_wire(&error).0, "42P01");
    assert_eq!(
        scalar(
            &mut e,
            "SELECT count(*) FROM pg_namespace WHERE nspname = 'gone'",
        ),
        Value::BigInt(0)
    );
    assert_eq!(
        scalar(
            &mut e,
            "SELECT count(*) FROM pg_inherits
             WHERE inhparent = 'public.items'::regclass",
        ),
        Value::BigInt(1)
    );
    e.execute("INSERT INTO items VALUES (7)").unwrap();
    assert_eq!(scalar(&mut e, "SELECT id FROM ONLY rest"), Value::Int(7));
}
