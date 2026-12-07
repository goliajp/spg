use spg_embedded::{Database, Value};

fn definition(db: &mut Database, name: &str) -> Vec<Vec<Value<'static>>> {
    db.query(&format!(
        "SELECT definition FROM pg_views WHERE schemaname = 'public' AND viewname = '{name}'"
    ))
    .unwrap()
}

#[test]
fn values_views_keep_visible_column_names_in_their_definitions() {
    let mut db = Database::open_in_memory();
    for (name, body, expected) in [
        (
            "aliased",
            "SELECT * FROM (VALUES (1 + 2, 'a'), (4, 'b')) AS v(n,s)",
            " SELECT n,\n    s\n   FROM ( VALUES ((1 + 2),'a'::text), (4,'b'::text)) v(n, s);",
        ),
        (
            "anonymous",
            "SELECT * FROM (VALUES (1, 'z'))",
            " SELECT column1,\n    column2\n   FROM ( VALUES (1,'z'::text)) unnamed_subquery;",
        ),
        (
            "partial",
            "SELECT src.* FROM (VALUES (1, 'z')) AS src(\"N\")",
            " SELECT \"N\",\n    column2\n   FROM ( VALUES (1,'z'::text)) src(\"N\", column2);",
        ),
    ] {
        db.execute(&format!("CREATE VIEW {name} AS {body}"))
            .unwrap();
        assert_eq!(definition(&mut db, name), vec![vec![Value::text(expected)]]);
    }
    assert_eq!(
        db.query("SELECT n, s FROM aliased ORDER BY n").unwrap(),
        vec![
            vec![Value::Int(3), Value::text("a")],
            vec![Value::Int(4), Value::text("b")]
        ]
    );
}

#[test]
fn typed_values_views_keep_their_definition_and_rows_after_reopening() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("values.db");
    let mut db = Database::open_path(&path).unwrap();
    db.execute(
        "CREATE VIEW dated AS SELECT label, id          FROM (VALUES ('2026-12-07'::date, 1), (NULL::date, 2)) AS src(label,id)",
    )
    .unwrap();
    let expected = vec![vec![Value::text(
        " SELECT label,\n    id\n   FROM ( VALUES ('2026-12-07'::date,1), (NULL::date,2)) src(label, id);",
    )]];
    let rows = vec![
        vec![
            Value::text("2026-12-07"),
            Value::Int(1),
            Value::text("date"),
        ],
        vec![Value::Null, Value::Int(2), Value::text("date")],
    ];
    let query = "SELECT label::text, id, pg_typeof(label)::text FROM dated ORDER BY id";
    assert_eq!(definition(&mut db, "dated"), expected);
    assert_eq!(db.query(query).unwrap(), rows);
    drop(db);

    let mut reopened = Database::open_path(&path).unwrap();
    assert_eq!(definition(&mut reopened, "dated"), expected);
    assert_eq!(reopened.query(query).unwrap(), rows);
}

#[test]
fn a_written_set_operation_does_not_become_values() {
    let mut db = Database::open_in_memory();
    db.execute(
        "CREATE VIEW written_union AS SELECT * FROM          (SELECT 1 AS column1, 'z'::text AS column2 UNION ALL SELECT 2, 'q'::text) AS src(n,s)",
    )
    .unwrap();
    let rows = definition(&mut db, "written_union");
    let Value::Text(text) = &rows[0][0] else {
        panic!("expected a definition, got {rows:?}");
    };
    assert!(text.contains("UNION ALL"), "{text}");
    assert!(!text.contains("VALUES"), "{text}");
    assert_eq!(
        db.query("SELECT n, s FROM written_union ORDER BY n")
            .unwrap(),
        vec![
            vec![Value::Int(1), Value::text("z")],
            vec![Value::Int(2), Value::text("q")]
        ]
    );
}
