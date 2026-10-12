//! 9.2.0 — PL/pgSQL's `CONSTANT` and `NOT NULL` declarations, as
//! PostgreSQL 18.6 takes them: assigning a constant (by `:=`, INTO or GET
//! DIAGNOSTICS, and SQLSTATE / SQLERRM in a handler) is refused when the
//! body is compiled, with 22005; NOT NULL needs an initial value, and a
//! NULL assigned to it fails with 22004. A FOR loop's own variable hides a
//! constant of the same name. SPG answered a syntax error.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn constants_and_not_null_variables() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (body, want) in [
        (
            "DECLARE c CONSTANT int := 1; BEGIN RAISE NOTICE '%', c; END",
            vec!["1"],
        ),
        (
            "DECLARE c CONSTANT int; BEGIN RAISE NOTICE '%', c; END",
            vec!["<NULL>"],
        ),
        (
            "DECLARE c CONSTANT int NOT NULL := 1; BEGIN RAISE NOTICE '%', c; END",
            vec!["1"],
        ),
        (
            "DECLARE c CONSTANT int := 1; BEGIN FOR c IN 1..2 LOOP RAISE NOTICE '%', c; \
             END LOOP; END",
            vec!["1", "2"],
        ),
        (
            "DECLARE c CONSTANT int := 1; BEGIN DECLARE c int := 5; BEGIN c := 6; \
             RAISE NOTICE '%', c; END; END",
            vec!["6"],
        ),
        (
            "DECLARE c int = 3; d int DEFAULT 4; BEGIN RAISE NOTICE '% %', c, d; END",
            vec!["3 4"],
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        let msgs = query(&mut s, &sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let notes: Vec<String> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .filter_map(|m| field(&m.body, b'M'))
            .collect();
        assert_eq!(notes, want, "{sql}");
    }
    let constant = |n: &str| format!("variable \"{n}\" is declared CONSTANT");
    for (sql, code, msg, at) in [
        (
            "DO $$ DECLARE c CONSTANT int := 1; BEGIN c := 2; END $$",
            "22005",
            constant("c"),
            Some("c := 2"),
        ),
        (
            "DO $$ DECLARE c CONSTANT int := 1; BEGIN SELECT 2 INTO c; END $$",
            "22005",
            constant("c"),
            Some("c; END"),
        ),
        (
            "DO $$ DECLARE c CONSTANT int := 1; BEGIN GET DIAGNOSTICS c = ROW_COUNT; END $$",
            "22005",
            constant("c"),
            Some("c = ROW"),
        ),
        (
            "DO $$ BEGIN PERFORM 1/0; EXCEPTION WHEN others THEN sqlerrm := 'x'; END $$",
            "22005",
            constant("sqlerrm"),
            Some("sqlerrm"),
        ),
        (
            "CREATE FUNCTION fc() RETURNS int LANGUAGE plpgsql AS $$ \
             DECLARE c CONSTANT int := 1; BEGIN c := 2; RETURN c; END $$",
            "22005",
            constant("c"),
            Some("c := 2"),
        ),
        (
            "DO $$ DECLARE c int NOT NULL; BEGIN END $$",
            "22004",
            String::from("variable \"c\" must have a default value, since it's declared NOT NULL"),
            Some("NOT NULL"),
        ),
        (
            "DO $$ DECLARE c int NOT NULL := 1; BEGIN c := NULL; END $$",
            "22004",
            String::from("null value cannot be assigned to variable \"c\" declared NOT NULL"),
            None,
        ),
        (
            "DO $$ DECLARE c int NOT NULL DEFAULT 1; BEGIN SELECT NULL INTO c; END $$",
            "22004",
            String::from("null value cannot be assigned to variable \"c\" declared NOT NULL"),
            None,
        ),
        (
            "DO $$ DECLARE c CONSTANT int := 1; BEGIN FOREACH c IN ARRAY ARRAY[5] LOOP END LOOP; END $$",
            "22005",
            constant("c"),
            Some("c IN"),
        ),
        (
            "DO $$ DECLARE c int NOT NULL := 1; BEGIN DECLARE c int; BEGIN END; c := NULL; END $$",
            "22004",
            String::from("null value cannot be assigned to variable \"c\" declared NOT NULL"),
            None,
        ),
        (
            "DO $$ DECLARE c int NOT NULL := NULL; BEGIN END $$",
            "22004",
            String::from("null value cannot be assigned to variable \"c\" declared NOT NULL"),
            None,
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M'), Some(msg), "{sql}");
        if let Some(at) = at {
            let want = sql.find(at).unwrap() + 1;
            assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
        }
    }
    ok(&mut s, "SELECT 1");
    child.kill().unwrap();
    child.wait().unwrap();
}
