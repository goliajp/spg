use spg_engine::Engine;

#[test]
fn matching_database_locale_needs_no_warning() {
    let mut engine = Engine::new();
    engine.set_database_collation("en_US.UTF-8").unwrap();
    engine.execute("CREATE TABLE sample (value text)").unwrap();

    for sql in [
        "CREATE DATABASE inherited LOCALE 'en_US.UTF-8'",
        "CREATE DATABASE copied TEMPLATE template0 LC_COLLATE 'en_US.UTF-8'",
    ] {
        engine.execute(sql).unwrap();
        assert!(engine.take_notices().is_empty(), "{sql}");
        assert_eq!(engine.database_collation(), "en_US.UTF-8", "{sql}");
    }
}

#[test]
fn template0_accepts_equivalent_locale_spellings_without_changing_existing_keys() {
    for (stored, requested) in [("en_US.UTF-8", "en_US.utf8"), ("en_US.utf8", "en_US.UTF-8")] {
        let mut engine = Engine::new();
        engine.set_database_collation(stored).unwrap();
        engine.execute("CREATE TABLE sample (value text)").unwrap();
        engine
            .execute("INSERT INTO sample VALUES ('Zebra'), ('apple'), ('Bob')")
            .unwrap();
        engine.execute("CREATE INDEX ON sample (value)").unwrap();

        engine
            .execute(&format!(
                "CREATE DATABASE copied WITH TEMPLATE = 'template0' LOCALE = '{requested}'"
            ))
            .unwrap();
        assert!(engine.take_notices().is_empty(), "{stored} / {requested}");
        assert_eq!(engine.database_collation(), stored);
        let result = engine
            .execute("SELECT value FROM sample WHERE value > 'b' ORDER BY value")
            .unwrap();
        let spg_engine::QueryResult::Rows { rows, .. } = result else {
            panic!("{result:?}");
        };
        assert_eq!(
            rows.into_iter()
                .map(|row| row.values[0].clone())
                .collect::<Vec<_>>(),
            [
                spg_storage::Value::text("Bob"),
                spg_storage::Value::text("Zebra")
            ]
        );
    }
}

#[test]
fn a_different_creation_locale_keeps_its_diagnostic() {
    let mut engine = Engine::new();
    engine.set_database_collation("en_US.UTF-8").unwrap();
    engine.execute("CREATE TABLE sample (value text)").unwrap();

    for sql in [
        "CREATE DATABASE copied TEMPLATE template0 LOCALE 'C'",
        "CREATE DATABASE inherited LOCALE 'en_US.utf8'",
        "CREATE DATABASE quoted TEMPLATE \"Template0\" LOCALE 'en_US.utf8'",
    ] {
        engine.execute(sql).unwrap();
        let notices = engine.take_notices();
        assert_eq!(notices.len(), 1, "{sql}");
        assert!(notices[0].message.contains("was not applied"), "{sql}");
        assert_eq!(engine.database_collation(), "en_US.UTF-8", "{sql}");
    }
}

#[test]
fn a_locale_declaration_before_tables_preserves_its_spelling() {
    let mut engine = Engine::new();
    engine.set_database_collation("en_US.UTF-8").unwrap();

    engine
        .execute("CREATE DATABASE copied TEMPLATE template0 LOCALE 'en_US.utf8'")
        .unwrap();

    assert_eq!(engine.database_collation(), "en_US.utf8");
}

#[test]
fn declaring_the_default_locale_still_records_it() {
    let mut engine = Engine::new();
    engine.execute("CREATE DATABASE copied LOCALE 'C'").unwrap();

    assert!(engine.take_notices().is_empty());
    assert!(engine.set_database_collation("en_US.utf8").is_err());
    assert_eq!(engine.database_collation(), "C");
}
