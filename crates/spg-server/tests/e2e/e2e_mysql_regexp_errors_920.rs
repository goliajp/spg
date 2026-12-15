//! 9.2.0 — the errors of MySQL's regexp functions, as MySQL 9.7.4 reports them.

use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, err_parts, exec_ok, query_rows, read_packet, spawn,
};

mod case_fold;
mod escapes;
mod nested_set;
mod options;
mod result_cross_db;
mod result_ctas;
mod result_latin1;
mod result_values;
mod result_wire;

fn illegal() -> (u16, String, String) {
    (
        3685,
        "HY000".into(),
        "Illegal argument to a regular expression.".into(),
    )
}

/// A NULL argument makes the answer NULL, but an empty pattern or a bad
/// match type beside it is still an error; a bad position beside it is not,
/// and a NULL match type answers NULL before the pattern is looked at.
#[test]
fn mysql_regexp_errors_stand_beside_a_null_argument() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_null_errors");
    exec_ok(&mut s, "CREATE TABLE t (p varchar(9))");
    exec_ok(&mut s, "INSERT INTO t VALUES ('')");
    let like = |name: &str| {
        (
            1210,
            "HY000".into(),
            format!("Incorrect arguments to {name}"),
        )
    };
    for (sql, want) in [
        ("SELECT regexp_like(NULL, '')", illegal()),
        ("SELECT regexp_like(NULL, p) FROM t", illegal()),
        ("SELECT regexp_replace('a', '', NULL)", illegal()),
        ("SELECT regexp_instr('a', '', NULL)", illegal()),
        ("SELECT regexp_like(NULL, 'a', 'x')", like("regexp_like")),
        ("SELECT regexp_like('a', NULL, 'x')", like("regexp_like")),
        ("SELECT regexp_like(NULL, '', 'x')", like("regexp_like")),
        (
            "SELECT regexp_substr(NULL, 'a', 1, 1, 'q')",
            like("regexp_substr"),
        ),
    ] {
        assert_eq!(err_of(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT regexp_instr(NULL, 'a', 0), regexp_instr('abc', NULL, 0), regexp_like(NULL, NULL), \
             regexp_like('a', '', NULL), regexp_replace('a', '', 'x', 1, 0, NULL)",
        ),
        [vec![None, None, None, None, None]]
    );
}

/// A constant return option other than 0 or 1 fails the prepare, and the
/// query when no row comes or the subject is NULL.
#[test]
fn mysql_regexp_instr_refuses_a_constant_return_option_before_any_row() {
    use crate::e2e_mysqlwire_stmt::send_prepare;

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_return_option");
    exec_ok(&mut s, "CREATE TABLE t (s varchar(9), n int)");
    let want = (
        1210,
        "HY000".into(),
        "Incorrect arguments to regexp_instr: return_option must be 1 or 0.".into(),
    );
    for sql in [
        "SELECT regexp_instr(s, 'b', 1, 1, 2) FROM t WHERE 1=0",
        "SELECT regexp_instr(NULL, 'b', 1, 1, 2)",
        "SELECT regexp_instr('abc', 'b', 1, 1, -1)",
        "SELECT regexp_instr('abc', 'b', 1, 1, 2, NULL)",
    ] {
        assert_eq!(err_of(&mut s, sql), want, "{sql}");
        send_prepare(&mut s, sql);
        assert_eq!(err_parts(&read_packet(&mut s).1), want, "prepare {sql}");
    }
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT regexp_instr(s, 'b', 1, 1, n + 2) FROM t WHERE 1=0"
        ),
        Vec::<Vec<Option<String>>>::new()
    );
}

/// Two binary strings are searched and replaced byte by byte.
#[test]
fn mysql_regexp_substr_and_replace_take_binary_strings() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_binary_results");
    exec_ok(&mut s, "CREATE TABLE t (b varbinary(9))");
    exec_ok(&mut s, "INSERT INTO t VALUES (X'61FF62FF')");
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT hex(regexp_substr(b, X'FF', 1, 2)), hex(regexp_replace(b, X'FF', X'00FE')), \
             hex(regexp_replace(b, X'FF', X'00FE', 1, 2)), \
             hex(regexp_replace(X'61FF62', X'28FF29', X'5B24315D')), \
             hex(regexp_substr(X'C3A9', X'2E')), regexp_substr(X'414243', X'62', 1, 1, 'i'), \
             regexp_substr(X'414243', X'62'), regexp_replace(X'616263', X'62', NULL) FROM t",
        ),
        [vec![
            Some("FF".into()),
            Some("6100FE6200FE".into()),
            Some("61FF6200FE".into()),
            Some("615BFF5D62".into()),
            Some("C3".into()),
            Some("B".into()),
            None,
            None,
        ]]
    );
    let bad_position = (
        1583,
        "42000".into(),
        "Incorrect parameters in the call to native function 'regexp_substr'".into(),
    );
    for (sql, want) in [
        ("SELECT regexp_substr(X'616263', X'')", illegal()),
        ("SELECT regexp_substr(X'616263', X'2E', 0)", bad_position),
        (
            "SELECT regexp_replace(X'616263', X'62', X'58', 1, 0, 'x')",
            (
                1210,
                "HY000".into(),
                "Incorrect arguments to regexp_replace".into(),
            ),
        ),
    ] {
        assert_eq!(err_of(&mut s, sql), want, "{sql}");
    }
}

/// REGEXP_REPLACE's replacement text as MySQL 9.7.4 reads it: a decimal
/// digit of any script names a group (`$１`), and `${name}` names a group
/// by the name `(?<name>…)` gave it.
#[test]
fn mysql_replacement_groups_by_any_digit_and_by_name() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regexp_replacement");
    for (sql, want) in [
        ("SELECT regexp_replace('abc','(b)','$１')", "abc"),
        ("SELECT regexp_replace('abc','(b)','[$١]')", "a[b]c"),
        ("SELECT regexp_replace('abc','(b)','[$１０]')", "a[b０]c"),
        ("SELECT regexp_replace('abc','(?<g>b)','${g}')", "abc"),
        (
            "SELECT regexp_replace('abc','(a)(?<g>b)(c)','[${g}$3]')",
            "[bc]",
        ),
        (
            "SELECT regexp_replace('a(bc','[(](?<g1>b)','<${g1}>')",
            "a<b>c",
        ),
        (
            "SELECT regexp_replace('abc','(?<g>b)','[\\\\${g}]')",
            "a[${g}]c",
        ),
        (
            "SELECT regexp_replace('a(b','[](](?<n>b)','<${n}>')",
            "a<b>",
        ),
        (
            "SELECT regexp_replace('a]b','[\\\\]](?<n>b)','<${n}>')",
            "a<b>",
        ),
        (
            "SELECT regexp_replace('a(b','\\\\((?<n>b)','<${n}>')",
            "a<b>",
        ),
        (
            "SELECT regexp_replace('xab','(?:x)(a)(?<n>b)','<${n}$1>')",
            "<ba>",
        ),
        (
            "SELECT regexp_replace('ab','(?=a)(?<n>a)(b)','<${n}$2>')",
            "<ab>",
        ),
        (
            "SELECT regexp_replace('ab','[[:alpha:]](?<n>b)','<${n}>')",
            "<b>",
        ),
        ("SELECT regexp_substr('abc','(?<g>b)')", "b"),
        ("SELECT regexp_instr('abc','(?<g>b)')", "2"),
    ] {
        assert_eq!(query_rows(&mut s, sql), [[Some(want.to_string())]], "{sql}");
    }
    let invalid = |message: &str, code| (code, "HY000".to_string(), message.to_string());
    for (sql, want) in [
        (
            "SELECT regexp_replace('abc','b','$１')",
            invalid("Index out of bounds in regular expression search.", 3686),
        ),
        (
            "SELECT regexp_replace('abc','(b)','${1}')",
            invalid("A capture group has an invalid name.", 3887),
        ),
        (
            "SELECT regexp_replace('abc','(?<g>b)','[${G}]')",
            invalid("A capture group has an invalid name.", 3887),
        ),
        (
            "SELECT regexp_like('abc','(?<g_x>b)')",
            invalid("A capture group has an invalid name.", 3887),
        ),
        (
            "SELECT regexp_replace('a[b','[a[](?<n>b)','<${n}>')",
            invalid(
                "The regular expression contains an unclosed bracket expression.",
                3696,
            ),
        ),
        (
            "SELECT regexp_like('ab','(?<n>a)(?<n>b)')",
            invalid("A capture group has an invalid name.", 3887),
        ),
        (
            "SELECT regexp_like('ab','(?<n>a)|(?<n>b)')",
            invalid("A capture group has an invalid name.", 3887),
        ),
        (
            "SELECT regexp_like('abc','(?<1g>b)')",
            invalid(
                "Syntax error in regular expression on line 1, character 4.",
                3688,
            ),
        ),
    ] {
        assert_eq!(err_of(&mut s, sql), want, "{sql}");
    }
}
