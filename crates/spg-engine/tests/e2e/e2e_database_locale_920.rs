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
