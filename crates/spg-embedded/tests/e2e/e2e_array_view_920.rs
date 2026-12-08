use spg_embedded::{Database, Value};

fn definition(db: &mut Database, name: &str) -> String {
    let rows = db
        .query(&format!(
            "SELECT definition FROM pg_views WHERE schemaname = 'public' AND viewname = '{name}'"
        ))
        .unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected one definition for {name}: {rows:?}");
    };
    let [Value::Text(text)] = row.as_slice() else {
        panic!("expected text for {name}: {row:?}");
    };
    text.to_string()
}

fn create_source(db: &mut Database) {
    db.execute("CREATE TABLE public.arr_src (id integer, score bigint)")
        .unwrap();
    db.execute("INSERT INTO arr_src VALUES (3, 10000000001), (1, 10000000002), (2, NULL)")
        .unwrap();
}

#[test]
fn array_subquery_views_keep_their_definition_and_values_after_reopening() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("array.db");
    let mut db = Database::open_path(&path).unwrap();
    create_source(&mut db);
    db.execute(
        "CREATE VIEW arr_ordered AS SELECT ARRAY(SELECT s.score FROM public.arr_src s ORDER BY s.id DESC) AS nums",
    )
    .unwrap();
    db.execute(
        "CREATE VIEW arr_empty AS SELECT ARRAY(SELECT score FROM arr_src WHERE id < 0) AS nums",
    )
    .unwrap();

    let expected = " SELECT ARRAY( SELECT s.score\n           FROM arr_src s\n          ORDER BY s.id DESC) AS nums;";
    let ordered = "SELECT nums::text, pg_typeof(nums)::text FROM arr_ordered";
    let empty = "SELECT nums::text, nums IS NULL, pg_typeof(nums)::text FROM arr_empty";
    check_array_views(&mut db, expected, ordered, empty);
    drop(db);
    let mut reopened = Database::open_path(&path).unwrap();
    check_array_views(&mut reopened, expected, ordered, empty);
}

fn check_array_views(db: &mut Database, expected: &str, ordered: &str, empty: &str) {
    assert_eq!(definition(db, "arr_ordered"), expected);
    assert_eq!(
        db.query("SELECT pg_get_viewdef('arr_ordered'::regclass, true)")
            .unwrap(),
        vec![vec![Value::text(expected)]]
    );
    assert!(definition(db, "arr_empty").contains("ARRAY( SELECT arr_src.score"));
    assert_eq!(
        db.query(ordered).unwrap(),
        vec![vec![
            Value::text("{10000000001,NULL,10000000002}"),
            Value::text("bigint[]"),
        ]]
    );
    assert_eq!(
        db.query(empty).unwrap(),
        vec![vec![
            Value::text("{}"),
            Value::Bool(false),
            Value::text("bigint[]")
        ]]
    );
}

#[test]
fn handwritten_array_agg_in_a_scalar_subquery_keeps_its_definition() {
    let mut db = Database::open_in_memory();
    create_source(&mut db);
    db.execute(
        r#"CREATE VIEW arr_written AS SELECT (SELECT array_agg("__spg_arr_c") FROM (SELECT score FROM arr_src ORDER BY id DESC) AS "__spg_arr_t"("__spg_arr_c")) AS nums"#,
    )
    .unwrap();
    let text = definition(&mut db, "arr_written");
    assert!(
        text.contains("array_agg(__spg_arr_t.__spg_arr_c)"),
        "{text}"
    );
    assert!(!text.contains("ARRAY("), "{text}");
    assert_eq!(
        db.query("SELECT nums::text FROM arr_written").unwrap(),
        vec![vec![Value::text("{10000000001,NULL,10000000002}")]]
    );
}

#[test]
fn a_saved_array_wrapper_keeps_its_empty_result_after_reopening() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("array.db");
    let mut db = Database::open_path(&path).unwrap();
    create_source(&mut db);
    db.execute(
        "CREATE VIEW arr_legacy AS SELECT (         SELECT array_agg(__spg_arr_c) FROM LATERAL (         SELECT score FROM arr_src WHERE id < 0) AS __spg_arr_t(__spg_arr_c)) AS nums",
    )
    .unwrap();
    let text = definition(&mut db, "arr_legacy");
    assert!(text.contains("FROM LATERAL"), "{text}");
    assert!(
        text.contains("array_agg(__spg_arr_t.__spg_arr_c)"),
        "{text}"
    );
    let read = "SELECT nums::text, nums IS NULL, pg_typeof(nums)::oid FROM arr_legacy";
    let before = db.query(read).unwrap();
    drop(db);
    let mut reopened = Database::open_path(&path).unwrap();
    assert_eq!(definition(&mut reopened, "arr_legacy"), text);
    assert_eq!(reopened.query(read).unwrap(), before);
    assert_eq!(
        before,
        vec![vec![
            Value::text("{}"),
            Value::Bool(false),
            Value::BigInt(1016)
        ]]
    );
}
