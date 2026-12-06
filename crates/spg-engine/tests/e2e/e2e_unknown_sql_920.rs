use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn ints() -> Engine {
    let mut e = Engine::new();
    assert_eq!(run(&mut e, "CREATE TABLE vals (a int)"), "");
    assert_eq!(run(&mut e, "INSERT INTO vals VALUES (1)"), "");
    e
}

fn enums() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TYPE mood AS ENUM ('sad', 'ok')",
        "CREATE TABLE moods (m mood)",
        "INSERT INTO moods VALUES ('sad')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

#[test]
fn nullif_reads_unknown_string_as_the_equality_operands_type() {
    let mut e = ints();
    assert_eq!(
        run(
            &mut e,
            "SELECT nullif(a,'1'), nullif('1',a), nullif(a,'2'), pg_typeof(nullif('2',a)) FROM vals"
        ),
        "||1|integer"
    );
    assert_eq!(
        run(&mut e, "SELECT a FROM vals WHERE nullif(a,'1') IS NULL"),
        "1"
    );
    assert_eq!(
        run(&mut e, "SELECT nullif(a,'x') FROM vals WHERE false"),
        "ERROR:  22P02: invalid input syntax for type integer: \"x\""
    );
}

#[test]
fn unary_plus_reads_an_unknown_literal_as_double_precision() {
    let mut e = Engine::new();
    assert_eq!(
        run(&mut e, "SELECT +'x'"),
        "ERROR:  22P02: invalid input syntax for type double precision: \"x\""
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT +'3.5', pg_typeof(+'3.5'), +NULL, pg_typeof(+NULL)"
        ),
        "3.5|double precision||double precision"
    );
}

#[test]
fn enum_case_validates_an_unselected_literal() {
    let mut e = enums();
    assert_eq!(
        run(
            &mut e,
            "SELECT CASE WHEN m='sad' THEN m ELSE 'zz' END FROM moods"
        ),
        "ERROR:  22P02: invalid input value for enum mood: \"zz\""
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT pg_typeof(CASE WHEN m='sad' THEN m ELSE 'ok' END) FROM moods"
        ),
        "mood"
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT cardinality(CASE WHEN true THEN ARRAY[m] ELSE '{ok}' END) FROM moods"
        ),
        "1"
    );
}

#[test]
fn enum_set_arms_validate_an_unknown_literal() {
    let mut e = enums();
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM (SELECT m FROM moods UNION ALL SELECT 'zz') u"
        ),
        "ERROR:  22P02: invalid input value for enum mood: \"zz\""
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM (SELECT 'zz' UNION ALL SELECT m FROM moods) u"
        ),
        "ERROR:  22P02: invalid input value for enum mood: \"zz\""
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT m,pg_typeof(m) FROM (SELECT m FROM moods UNION ALL SELECT 'ok') u ORDER BY m"
        ),
        "sad|mood\nok|mood"
    );
}

#[test]
fn string_functions_do_not_implicitly_cast_an_enum_to_text() {
    let mut e = enums();
    for f in ["lower", "length"] {
        let sql = format!("SELECT {f}(m) FROM moods WHERE false");
        let err = run(&mut e, &sql);
        assert!(
            err.starts_with(&format!("ERROR:  42883: function {f}(mood) does not exist")),
            "{err}"
        );
    }
    assert_eq!(
        run(&mut e, "SELECT lower(m::text), length(m::text) FROM moods"),
        "sad|3"
    );
}

#[test]
fn two_unknown_set_arms_become_text_before_the_next_arm() {
    let mut e = Engine::new();
    for sql in [
        "SELECT NULL b UNION ALL SELECT 'x' UNION ALL SELECT 1",
        "(SELECT NULL b UNION ALL SELECT 'x') UNION ALL SELECT 1",
        "SELECT NULL b UNION ALL (SELECT 'x' UNION ALL SELECT 'y') UNION ALL SELECT 1",
        "VALUES (NULL), ('x') UNION ALL SELECT 1",
        "SELECT NULL b UNION ALL VALUES ('x'), ('y') UNION ALL SELECT 1",
    ] {
        assert_eq!(
            run(&mut e, sql),
            "ERROR:  42804: UNION types text and integer cannot be matched",
            "{sql}",
        );
    }
    assert_eq!(
        run(
            &mut e,
            "SELECT NULL b UNION SELECT '2' INTERSECT SELECT 2 ORDER BY b NULLS FIRST"
        ),
        "\n2",
    );
    assert_eq!(run(&mut e, "VALUES (NULL), ('2'), (1)"), "\n2\n1");
}

#[test]
fn previously_logged_set_operation_keeps_the_old_type_resolution_on_replay() {
    let mut e = Engine::new();
    assert_eq!(run(&mut e, "CREATE TABLE dst (b int)"), "");
    let sql = "INSERT INTO dst SELECT NULL b UNION ALL SELECT '2' UNION ALL SELECT 1";
    e.replay_as_older_release(true);
    let replay = spg_engine::replaying_committed(|| run(&mut e, sql));
    e.replay_as_older_release(false);
    assert_eq!(replay, "");
    assert_eq!(
        run(&mut e, "SELECT b FROM dst ORDER BY b NULLS FIRST"),
        "\n1\n2"
    );
    assert_eq!(
        run(&mut e, sql),
        "ERROR:  42804: UNION types text and integer cannot be matched",
    );
}

#[test]
fn a_view_keeps_the_text_type_selected_for_unknown_set_arms() {
    let mut e = Engine::new();
    assert_eq!(
        run(
            &mut e,
            "CREATE VIEW unknowns AS SELECT NULL b UNION ALL SELECT 'x'"
        ),
        ""
    );
    let body = run(&mut e, "SELECT pg_get_viewdef('unknowns'::regclass)");
    assert!(
        body.contains("NULL::text") && body.contains("'x'::text"),
        "{body}"
    );
    assert_eq!(run(&mut e, &format!("CREATE VIEW restored AS {body}")), "");
    assert_eq!(
        run(
            &mut e,
            "SELECT pg_typeof(b), b IS NULL FROM restored ORDER BY b NULLS FIRST"
        ),
        "text|t\ntext|f",
    );
}
