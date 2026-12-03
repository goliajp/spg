//! 9.2.0 — a text array literal nests to six dimensions, as every other
//! element type's does, and what is wrong with one is reported on the
//! whole literal. The answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_text_array_literal_nests_past_two_dimensions() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    for (literal, want) in [
        ("{{{a}}}", "{{{a}}}"),
        (
            "{{{a,b},{c,d}},{{e,f},{g,h}}}",
            "{{{a,b},{c,d}},{{e,f},{g,h}}}",
        ),
        ("{ { {a} } }", "{{{a}}}"),
        ("{{{{a}}}}", "{{{{a}}}}"),
        ("{{{{{{a}}}}}}", "{{{{{{a}}}}}}"),
        (
            r#"{{{"a b","c,d"},{NULL,"NULL"}}}"#,
            r#"{{{"a b","c,d"},{NULL,"NULL"}}}"#,
        ),
        (r#"{{{"{x}"}}}"#, r#"{{{"{x}"}}}"#),
        (r#"{{"{{x"}}"#, r#"{{"{{x"}}"#),
        ("{{{}}}", "{}"),
        ("{{}}", "{}"),
    ] {
        assert_eq!(one(&mut s, &format!("SELECT '{literal}'::text[]")), want);
        let read = format!("SELECT x::text[] FROM (VALUES ('{literal}'::text)) v(x)");
        assert_eq!(one(&mut s, &read), want, "{read}");
    }
    for (sql, want) in [
        ("SELECT array_dims('{{{a}}}'::text[])", "[1:1][1:1][1:1]"),
        ("SELECT ('{{{a,b}}}'::text[])[1][1][2]", "b"),
        (
            "SELECT '{{{a}}}'::text[] || '{{b}}'::text[]",
            "{{{a}},{{b}}}",
        ),
        ("SELECT '{{{a}}}'::text[] = ARRAY[[['a']]]", "t"),
        ("SELECT unnest('{{{a,b},{c,d}}}'::text[])", "a,b,c,d"),
        ("SELECT '{{{1}}}'::varchar[]", "{{{1}}}"),
        ("SELECT '{{{ab}}}'::varchar(1)[]", "{{{a}}}"),
        ("SELECT '{{{1}}}'::char(3)[]", "{{{\"1  \"}}}"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "CREATE TABLE n2 (t text[])");
    ok(&mut s, "INSERT INTO n2 VALUES ('{{{a}}}')");
    assert_eq!(one(&mut s, "SELECT t::text::text[] FROM n2"), "{{{a}}}");
}

#[test]
fn a_malformed_nested_text_array_is_reported_whole() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    let ragged = "Multidimensional arrays must have sub-arrays with matching dimensions.";
    for (literal, detail) in [
        ("{{{a},{b}}", "Unexpected end of input."),
        ("{{{a}},{b}}", ragged),
        ("{{{a},{b,c}}}", ragged),
        ("{{a,{b}}}", ragged),
        ("{{{a}}", "Unexpected end of input."),
        ("{{{a}}}}", "Junk after closing right brace."),
        ("{{{a},}}", "Unexpected \"}\" character."),
    ] {
        assert_eq!(
            err_detail(&mut s, &format!("SELECT '{literal}'::text[]")),
            (
                format!("22P02 malformed array literal: \"{literal}\""),
                detail.to_string()
            )
        );
    }
    assert_eq!(
        err(&mut s, "SELECT '{{{{{{{a}}}}}}}'::text[]"),
        "54000 number of array dimensions exceeds the maximum allowed (6)"
    );
    // refused at the seventh brace, however many follow
    let deep = format!("SELECT '{}'::text[]", "{".repeat(60_000));
    assert_eq!(
        err(&mut s, &deep),
        "54000 number of array dimensions exceeds the maximum allowed (6)"
    );
}
