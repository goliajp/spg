//! A committed block that handled a legacy 42883 still handles it on replay.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn assert_replayed_handler(expression: &str) {
    let mut engine = Engine::new();
    assert_eq!(run(&mut engine, "CREATE TABLE handled (v text)"), "");
    let block = format!(
        "DO $$ BEGIN PERFORM {expression}; \
         EXCEPTION WHEN SQLSTATE '42883' THEN INSERT INTO handled VALUES ('caught'); END $$"
    );
    engine.replay_as_older_release(true);
    let replayed = spg_engine::replaying_committed(|| run(&mut engine, &block));
    engine.replay_as_older_release(false);
    assert_eq!(replayed, "", "{expression}");
    assert_eq!(run(&mut engine, "SELECT v FROM handled"), "caught");
}

#[test]
fn a_reg_cast_handler_replays_with_the_old_sqlstate() {
    assert_replayed_handler("'pg_class'::regclass::regtype");
    assert_replayed_handler("'int4'::regtype::regclass");
}

#[test]
fn a_number_picture_handler_replays_with_the_old_sqlstate() {
    for picture in ["TH", "SS", "FM9.99EEEE", "9EEEE9"] {
        assert_replayed_handler(&format!("to_char(1234, '{picture}')"));
    }
}

#[test]
fn old_stored_handlers_keep_their_error_codes_in_index_keys() {
    let mut engine = Engine::new();
    assert_eq!(run(&mut engine, "CREATE TABLE indexed (v int)"), "");
    assert_eq!(run(&mut engine, "INSERT INTO indexed VALUES (1)"), "");
    let setup = "CREATE FUNCTION compat_key(int) RETURNS int IMMUTABLE LANGUAGE plpgsql AS $$
        BEGIN
            PERFORM 'pg_class'::regclass::regtype;
            RETURN 0;
        EXCEPTION WHEN SQLSTATE '42883' THEN
            BEGIN
                PERFORM to_char($1, 'TH');
                RETURN 0;
            EXCEPTION WHEN SQLSTATE '42883' THEN
                RETURN $1;
            END;
        END $$";
    engine.replay_as_older_release(true);
    let outcomes = spg_engine::replaying_committed(|| {
        [
            run(&mut engine, setup),
            run(
                &mut engine,
                "CREATE INDEX compat_idx ON indexed (compat_key(v))",
            ),
        ]
    });
    engine.replay_as_older_release(false);
    assert_eq!(outcomes, ["", ""]);
    assert_eq!(run(&mut engine, "INSERT INTO indexed VALUES (2)"), "");
    assert_eq!(
        run(&mut engine, "SELECT v FROM indexed WHERE compat_key(v) = 2"),
        "2"
    );
}

#[test]
fn a_nested_regclass_handler_replays_with_the_old_sqlstate_and_message() {
    for literal in [
        "[1:1][1:2]={{pg_class,pg_type}}",
        "{{pg_class,pg_type}}",
        "[0:1]={pg_class,pg_type}",
    ] {
        let mut engine = Engine::new();
        assert_eq!(run(&mut engine, "CREATE TABLE handled (v text)"), "");
        let block = format!(
            "DO $$ BEGIN
                INSERT INTO handled SELECT '{literal}'::regclass[]::text;
             EXCEPTION WHEN SQLSTATE '42883' THEN
                INSERT INTO handled VALUES (SQLERRM);
             END $$"
        );
        engine.replay_as_older_release(true);
        let replayed = spg_engine::replaying_committed(|| run(&mut engine, &block));
        engine.replay_as_older_release(false);
        assert_eq!(replayed, "", "{literal}");
        assert_eq!(
            run(&mut engine, "SELECT v FROM handled"),
            format!("malformed array literal: \"{literal}\"")
        );
    }
}

#[test]
fn an_old_nested_regclass_handler_keeps_its_index_keys() {
    let mut engine = Engine::new();
    assert_eq!(run(&mut engine, "CREATE TABLE indexed (v int)"), "");
    assert_eq!(run(&mut engine, "INSERT INTO indexed VALUES (1)"), "");
    let definition =
        "CREATE FUNCTION nested_array_key(int) RETURNS int IMMUTABLE LANGUAGE plpgsql AS $$
        BEGIN
            PERFORM '{{pg_class,pg_type}}'::regclass[];
            RETURN 0;
        EXCEPTION WHEN OTHERS THEN
            RETURN $1;
        END $$";
    engine.replay_as_older_release(true);
    let outcomes = spg_engine::replaying_committed(|| {
        [
            run(&mut engine, definition),
            run(
                &mut engine,
                "CREATE UNIQUE INDEX nested_array_idx ON indexed (nested_array_key(v))",
            ),
        ]
    });
    engine.replay_as_older_release(false);
    assert_eq!(outcomes, ["", ""]);
    assert_eq!(run(&mut engine, "SELECT nested_array_key(2)"), "2");
    assert_eq!(run(&mut engine, "INSERT INTO indexed VALUES (2)"), "");
    assert_eq!(
        run(
            &mut engine,
            "SELECT v FROM indexed WHERE nested_array_key(v) = 2"
        ),
        "2"
    );
}

#[test]
fn a_jsonb_insert_handler_replays_with_the_old_sqlstate_and_message() {
    let mut engine = Engine::new();
    assert_eq!(run(&mut engine, "CREATE TABLE handled (v text)"), "");
    let block = r#"DO $$ BEGIN
        PERFORM jsonb_insert('{"a":1}','{a}','2');
    EXCEPTION WHEN SQLSTATE '42883' THEN
        INSERT INTO handled VALUES (SQLERRM);
    END $$"#;
    engine.replay_as_older_release(true);
    let replayed = spg_engine::replaying_committed(|| run(&mut engine, block));
    engine.replay_as_older_release(false);
    assert_eq!(replayed, "");
    assert_eq!(
        run(&mut engine, "SELECT v FROM handled"),
        r#"jsonb_insert(): cannot replace existing key "a""#
    );
}

#[test]
fn an_old_jsonb_insert_handler_keeps_its_expression_index_keys() {
    let mut engine = Engine::new();
    assert_eq!(run(&mut engine, "CREATE TABLE indexed (v int)"), "");
    assert_eq!(run(&mut engine, "INSERT INTO indexed VALUES (1)"), "");
    let setup = r#"CREATE FUNCTION compat_key(int) RETURNS int IMMUTABLE LANGUAGE plpgsql AS $$
        BEGIN
            PERFORM jsonb_insert('{"a":1}','{a}','2');
            RETURN 0;
        EXCEPTION WHEN SQLSTATE '42883' THEN
            RETURN $1;
        END $$"#;
    engine.replay_as_older_release(true);
    let outcomes = spg_engine::replaying_committed(|| {
        [
            run(&mut engine, setup),
            run(
                &mut engine,
                "CREATE INDEX compat_idx ON indexed (compat_key(v))",
            ),
        ]
    });
    engine.replay_as_older_release(false);
    assert_eq!(outcomes, ["", ""]);
    assert_eq!(run(&mut engine, "INSERT INTO indexed VALUES (2)"), "");
    assert_eq!(
        run(&mut engine, "SELECT v FROM indexed WHERE compat_key(v) = 1"),
        "1"
    );
    assert_eq!(
        run(&mut engine, "SELECT v FROM indexed WHERE compat_key(v) = 2"),
        "2"
    );
}

#[test]
fn an_old_jsonb_insert_handler_catches_the_error_from_dynamic_sql() {
    let mut engine = Engine::new();
    let setup = r#"CREATE FUNCTION compat_dynamic() RETURNS text LANGUAGE plpgsql AS $$
        BEGIN
            EXECUTE 'SELECT jsonb_insert(''{"a":1}'',''{a}'',''2'')';
            RETURN NULL;
        EXCEPTION WHEN SQLSTATE '42883' THEN
            RETURN SQLERRM;
        END $$"#;
    engine.replay_as_older_release(true);
    let created = spg_engine::replaying_committed(|| run(&mut engine, setup));
    engine.replay_as_older_release(false);
    assert_eq!(created, "");
    assert_eq!(
        run(&mut engine, "SELECT compat_dynamic()"),
        r#"jsonb_insert(): cannot replace existing key "a""#
    );
}

#[test]
fn old_dynamic_sql_keeps_its_array_and_json_shape_errors() {
    let expressions = [
        "'{{pg_class,pg_type}}'::regclass[]",
        r#"json_array_elements('{"a":1}')"#,
    ];
    let actual = expressions.map(|expression| {
        let mut engine = Engine::new();
        let definition = format!(
            "CREATE FUNCTION shape_error() RETURNS text LANGUAGE plpgsql AS $$
                BEGIN
                    EXECUTE $query$SELECT {expression}$query$;
                    RETURN 'ok';
                EXCEPTION WHEN OTHERS THEN
                    RETURN SQLSTATE;
                END $$"
        );
        engine.replay_as_older_release(true);
        let created = spg_engine::replaying_committed(|| run(&mut engine, &definition));
        engine.replay_as_older_release(false);
        assert_eq!(created, "", "{expression}");
        run(&mut engine, "SELECT shape_error()")
    });
    assert_eq!(actual, ["42883", "42883"]);
}
