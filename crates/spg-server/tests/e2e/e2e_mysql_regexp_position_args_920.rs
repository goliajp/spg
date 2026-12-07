//! 9.2.0 — under MySQL the regexp functions take a position, an
//! occurrence, a return option and a match type, and answer as MySQL 9.7.4
//! does: `regexp_replace('abcabc','b','X',1,2)` is `abcaXc`. A number
//! argument was read as text, so every call with a position failed with
//! `integer arg required`; the functions also answered with PostgreSQL's
//! rules (first match only, `.` across newlines, `\N` groups, no NULL for a
//! NULL position).

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

#[test]
fn mysql_regexp_functions_take_position_occurrence_and_match_type() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for (sql, want) in [
        ("regexp_replace('abcabc','b','X')", Some("aXcaXc")),
        ("regexp_replace('abcabc','b','X',3)", Some("abcaXc")),
        ("regexp_replace('abcabc','b','X',1,2)", Some("abcaXc")),
        ("regexp_replace('abcabc','b','X',1,0)", Some("aXcaXc")),
        ("regexp_replace('abcabc','b','X',1,-1)", Some("aXcabc")),
        ("regexp_replace('abcabc','b','X',1,5)", Some("abcabc")),
        ("regexp_replace('abcabc','b','X',7)", Some("abcabc")),
        ("regexp_replace('abcabc','B','X',1,0,'i')", Some("aXcaXc")),
        ("regexp_replace('abcabc','B','X',1,0,'c')", Some("abcabc")),
        ("regexp_replace('AbAb','a','x',1,2,'i')", Some("Abxb")),
        ("regexp_replace('abcabc','b','X',null)", None),
        ("regexp_replace('abcabc','b','X',1,null)", None),
        ("regexp_replace('abcabc','b','X',1,1,null)", None),
        ("regexp_replace(12321,2,9,1,2)", Some("12391")),
        ("regexp_replace('abc','(a)(b)','$2$1')", Some("bac")),
        ("regexp_replace('aaa','a*','X')", Some("XX")),
        ("regexp_replace('abc','x*','-')", Some("-a-b-c-")),
        ("regexp_instr('abcabc','b')", Some("2")),
        ("regexp_instr('abcabc','b',3)", Some("5")),
        ("regexp_instr('abcabc','b',1,2)", Some("5")),
        ("regexp_instr('abcabc','b',1,2,1)", Some("6")),
        ("regexp_instr('AbcAbc','a',1,2,0,'i')", Some("4")),
        ("regexp_instr('abcabc','b',1,3)", Some("0")),
        ("regexp_instr('abcabc','b',1,0)", Some("2")),
        ("regexp_instr('abcabc','b',6)", Some("0")),
        ("regexp_instr('abcabc','b','3')", Some("5")),
        ("regexp_instr('abcabc','b',2.5)", Some("5")),
        ("regexp_instr('','b',2)", Some("0")),
        ("regexp_instr('abcabc','b',1,null)", None),
        ("regexp_instr(12321,2,1,2)", Some("4")),
        ("regexp_substr('abcabc','b.',1,2)", Some("bc")),
        ("regexp_substr('AbcAbc','a.',1,2,'i')", Some("Ab")),
        ("regexp_substr('abcabc','b.',1,3)", None),
        ("regexp_substr('abcabc','b.',1,0)", Some("bc")),
        ("regexp_substr('abcabc','b.',7)", None),
        ("regexp_substr('abcabc','b.',null)", None),
        ("regexp_substr(12321,2,1,2)", Some("2")),
        ("regexp_like('AbA','^a','i')", Some("1")),
        ("regexp_like('abc','B')", Some("1")),
        ("regexp_like('AbA','^a','c')", Some("0")),
        ("regexp_like('a\\nb','^b$')", Some("0")),
        ("regexp_like('a\\nb','^b$','m')", Some("1")),
        ("regexp_like('a\\nb','a.b')", Some("0")),
        ("regexp_like('a\\nb','a.b','n')", Some("1")),
        ("regexp_like('a\\rb','^b$','m')", Some("1")),
        ("regexp_like('a\\rb','^b$','mu')", Some("0")),
        (
            "regexp_replace('a\\r\\nb','^','X',1,0,'m')",
            Some("Xa\r\nXb"),
        ),
        ("regexp_like('a\u{b}b','^b$','m')", Some("1")),
        ("regexp_like('a\u{c}b','a.b')", Some("0")),
        ("regexp_like('a\u{85}b','^b$','m')", Some("1")),
        ("regexp_replace('a\\n','^','X',1,0,'m')", Some("Xa\n")),
        ("regexp_replace('a\\n','^','X',1,0,'mu')", Some("Xa\n")),
    ] {
        let rows = query_rows(&mut s, &format!("select {sql}"));
        assert_eq!(rows[0][0].as_deref(), want, "{sql}");
        // no argument is read as a number it is not
        assert!(query_rows(&mut s, "show warnings").is_empty(), "{sql}");
    }
    let bounds = "Index out of bounds in regular expression search.";
    let native = |f: &str| {
        (
            1583,
            "42000".to_string(),
            format!("Incorrect parameters in the call to native function '{f}'"),
        )
    };
    let refused = |m: &str| (1210, "HY000".to_string(), m.to_string());
    for (sql, want) in [
        (
            "regexp_replace('abcabc','b','X',0)",
            native("regexp_replace"),
        ),
        (
            "regexp_replace('abcabc','b','X',8)",
            (3686, "HY000".into(), bounds.into()),
        ),
        (
            "regexp_instr('abcabc','b',0)",
            (3686, "HY000".into(), bounds.into()),
        ),
        (
            "regexp_instr('abcabc','b',7)",
            (3686, "HY000".into(), bounds.into()),
        ),
        ("regexp_substr('abcabc','b.',0)", native("regexp_substr")),
        (
            "regexp_substr('abcabc','b.',8)",
            (3686, "HY000".into(), bounds.into()),
        ),
        (
            "regexp_instr('abcabc','b',1,1,2)",
            refused("Incorrect arguments to regexp_instr: return_option must be 1 or 0."),
        ),
        (
            "regexp_replace('abc','b','X',1,0,'q')",
            refused("Incorrect arguments to regexp_replace"),
        ),
        (
            "regexp_like('abc','a b c','x')",
            refused("Incorrect arguments to regexp_like"),
        ),
        (
            "regexp_replace('abc','','X')",
            (
                3685,
                "HY000".into(),
                "Illegal argument to a regular expression.".into(),
            ),
        ),
    ] {
        assert_eq!(err_of(&mut s, &format!("select {sql}")), want, "{sql}");
    }
}

/// Over two binary strings regexp_like still reads its match type.
#[test]
fn mysql_binary_regexp_like_keeps_match_type() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for (sql, want) in [
        ("regexp_like(_binary'a\\nb', _binary'a.b', 'n')", "1"),
        ("regexp_like(_binary'a\\nb', _binary'a.b')", "0"),
        ("regexp_like(_binary'a\\nb', _binary'^b$', 'm')", "1"),
        ("regexp_like(_binary'abc', _binary'B', 'i')", "1"),
        ("regexp_like(_binary'abc', _binary'B')", "0"),
        ("regexp_like(binary 'a\\nb', binary 'a.b', 'n')", "1"),
        ("regexp_like(binary 'a\\nb', binary 'a.b')", "0"),
        ("regexp_like(x'610a62', x'612e62', 'n')", "1"),
        ("regexp_like(x'610a62', x'5e6224', 'm')", "1"),
        ("regexp_like(binary 'abc', binary 'B', 'i')", "1"),
        ("regexp_like(x'616263', x'42', 'i')", "1"),
        ("regexp_like(x'616263', x'42')", "0"),
    ] {
        let rows = query_rows(&mut s, &format!("select {sql}"));
        assert_eq!(rows[0][0].as_deref(), Some(want), "{sql}");
    }
    for sql in [
        "select regexp_like(_binary'a', _binary'a', 'q')",
        "select regexp_like(binary 'a', binary 'a', 'q')",
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (
                1210,
                "HY000".to_string(),
                "Incorrect arguments to regexp_like".to_string()
            ),
            "{sql}"
        );
    }
}

/// A replacement reads as ICU reads it, as MySQL 9.7.4 answers.
#[test]
fn mysql_regexp_replace_reads_the_replacement_as_icu() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    let eleven = "'abcdefghijk','(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)'";
    let ten = "'abcdefghij','(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)'";
    for (sql, want) in [
        ("'abc','(b)','$10'".to_string(), "ab0c"),
        ("'abc','(b)','$01'".to_string(), "abc"),
        ("'abc','(b)','$0$0'".to_string(), "abbc"),
        (format!("{eleven},'$10'"), "j"),
        (format!("{eleven},'$11'"), "k"),
        (format!("{eleven},'$12'"), "a2"),
        (format!("{eleven},'$111'"), "k1"),
        (format!("{ten},'$100'"), "j0"),
        ("'abc','b','x\\\\'".to_string(), "axc"),
        ("'abc','b','\\\\'".to_string(), "ac"),
        ("'abc','b','\\\\$1'".to_string(), "a$1c"),
        ("'abc','b','\\\\\\\\'".to_string(), "a\\c"),
        ("'abc','b','\\\\n'".to_string(), "anc"),
        ("'abc','(x)?b','[$1]'".to_string(), "a[]c"),
        // no match, so nothing names the missing group
        ("'ac','b','$1'".to_string(), "ac"),
        ("'abc','b','$1',3".to_string(), "abc"),
    ] {
        let rows = query_rows(&mut s, &format!("select regexp_replace({sql})"));
        assert_eq!(rows[0][0].as_deref(), Some(want), "{sql}");
    }
    let bounds = (
        3686,
        "HY000".to_string(),
        "Index out of bounds in regular expression search.".to_string(),
    );
    let name = (
        3887,
        "HY000".to_string(),
        "A capture group has an invalid name.".to_string(),
    );
    for (sql, want) in [
        ("'abc','b','$1'", &bounds),
        ("'abc','(b)','$2'", &bounds),
        ("'abcb','b','$1',1,2", &bounds),
        ("'abc','b','$x'", &name),
        ("'abc','b','$'", &name),
        ("'abc','b','x$'", &name),
        ("'abc','b','$$'", &name),
        ("'abc','(b)','${1}'", &name),
    ] {
        let got = err_of(&mut s, &format!("select regexp_replace({sql})"));
        assert_eq!(&got, want, "{sql}");
    }
}

/// Without `c` or `i` the case follows the arguments' collation: the
/// default `utf8mb4_0900_ai_ci` ignores it, a `_bin` or `_cs` column, a
/// `COLLATE` clause or a byte-wise session keeps it.
#[test]
fn mysql_regexp_case_follows_collation() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "create table rc (a varchar(10), b varchar(10) collate utf8mb4_bin, \
         c varchar(10) collate utf8mb4_0900_as_cs, f text collate utf8mb4_general_ci)",
    );
    exec_ok(&mut s, "insert into rc values ('abc','abc','abc','abc')");
    let one = |s: &mut std::net::TcpStream, sql: &str| {
        query_rows(s, sql)[0][0]
            .clone()
            .unwrap_or_else(|| "NULL".into())
    };
    for (sql, want) in [
        ("select regexp_like('CamelCase','CAMELCASE')", "1"),
        ("select regexp_replace('abcABC','b','X')", "aXcAXC"),
        ("select regexp_instr('xB','b')", "2"),
        ("select regexp_substr('xBy','b')", "B"),
        ("select 'abc' regexp 'B'", "1"),
        ("select 'abc' not rlike 'B'", "0"),
        ("select regexp_like('abc','B','c')", "0"),
        ("select regexp_like('abc','B','ic')", "0"),
        ("select regexp_like('abc' collate utf8mb4_bin,'B')", "0"),
        ("select regexp_like('abc','B' collate utf8mb4_bin)", "0"),
        (
            "select regexp_like('abc' collate utf8mb4_0900_as_cs,'B')",
            "0",
        ),
        (
            "select regexp_like('abc' collate utf8mb4_general_ci,'B')",
            "1",
        ),
        ("select regexp_like('abc' collate utf8mb4_bin,'B','i')", "1"),
        (
            "select regexp_replace('abcABC' collate utf8mb4_bin,'b','X')",
            "aXcABC",
        ),
        ("select 'abc' collate utf8mb4_bin regexp 'B'", "0"),
        ("select regexp_like(a,'B') from rc", "1"),
        ("select regexp_like(b,'B') from rc", "0"),
        ("select regexp_like(c,'B') from rc", "0"),
        ("select regexp_like(f,'B') from rc", "1"),
        ("select a regexp 'B' from rc", "1"),
        ("select b regexp 'B' from rc", "0"),
        ("select c regexp 'B' from rc", "0"),
        ("select regexp_replace(b,'b','X') from rc", "aXc"),
        ("select regexp_instr(b,'B') from rc", "0"),
        ("select regexp_substr(b,'B') from rc", "NULL"),
        ("select regexp_replace(a,'B','X') from rc", "aXc"),
        ("select regexp_like(b,'B','i') from rc", "1"),
        ("select regexp_like(a,'B','c') from rc", "0"),
        ("select regexp_like('ABC',b) from rc", "0"),
        ("select regexp_like(a collate utf8mb4_bin,'B') from rc", "0"),
        ("select regexp_like(upper(b),'b') from rc", "0"),
        ("select regexp_like(concat(b,'x'),'B') from rc", "0"),
        ("select count(*) from rc where a regexp 'B'", "1"),
        ("select count(*) from rc where b regexp 'B'", "0"),
        ("select count(*) from rc where regexp_like(b,'B')", "0"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    exec_ok(&mut s, "set names utf8mb4 collate utf8mb4_bin");
    assert_eq!(one(&mut s, "select regexp_like('abc','B')"), "0");
    assert_eq!(one(&mut s, "select 'abc' regexp 'B'"), "0");
    exec_ok(&mut s, "set names utf8mb4");
    assert_eq!(one(&mut s, "select regexp_like('abc','B')"), "1");
}

#[test]
fn mysql_end_anchors_keep_final_terminators_separate_from_multiline_matching() {
    let (_guard, addr) = spawn();
    let mut session = auth_open_mode(&addr);
    for (text, want) in [
        (r"'a'", ["1", "1", "1", "1", "1", "1", "1", "1"]),
        (r"'a\n'", ["1", "1", "1", "1", "1", "1", "1", "0"]),
        (r"'a\r'", ["1", "1", "0", "0", "1", "1", "1", "0"]),
        (r"'a\r\n'", ["1", "1", "0", "0", "1", "1", "1", "0"]),
        (r"'a\nb'", ["0", "1", "0", "1", "0", "0", "0", "0"]),
        (r"'a\r\nb'", ["0", "1", "0", "0", "0", "0", "0", "0"]),
        (r"'a\n\n'", ["0", "1", "0", "1", "0", "0", "0", "0"]),
        ("'a\u{85}'", ["1", "1", "0", "0", "1", "1", "1", "0"]),
        ("'a\u{2028}'", ["1", "1", "0", "0", "1", "1", "1", "0"]),
    ] {
        let sql = format!(
            "select regexp_like({text},'a$'), regexp_like({text},'a$','m'),             regexp_like({text},'a$','u'), regexp_like({text},'a$','mu'),             regexp_like({text},'a\\\\Z'), regexp_like({text},'a\\\\Z','m'),             regexp_like({text},'a\\\\Z','u'), regexp_like({text},'a\\\\z')"
        );
        let rows = query_rows(&mut session, &sql);
        let got: Vec<_> = rows[0]
            .iter()
            .map(|value| value.as_deref().unwrap())
            .collect();
        assert_eq!(got, want, "{text}");
    }
    let sql = concat!(
        r"select regexp_like('a\nb','\\Ab','m'), regexp_like('a\nb','^b','m'), ",
        r"regexp_instr('a\r\n','$'), regexp_instr('a\r\n','$',1,2), ",
        r"regexp_substr('a\n','a$'), regexp_replace('a\n','a$','X')",
    );
    let rows = query_rows(&mut session, sql);
    let got: Vec<_> = rows[0]
        .iter()
        .map(|value| value.as_deref().unwrap())
        .collect();
    assert_eq!(got, ["0", "1", "2", "4", "a", "X\n"]);
}

#[test]
fn mysql_regexp_compile_errors_use_mysql_diagnostics() {
    use crate::e2e_mysqlwire_query::{err_parts, read_packet, write_packet};
    use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};

    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode(&addr);
    for (pattern, errno, message) in [
        (
            "*abc",
            3688,
            "Syntax error in regular expression on line 1, character 1.",
        ),
        (
            "😀|*b",
            3688,
            "Syntax error in regular expression on line 1, character 3.",
        ),
        (
            "[abc",
            3696,
            "The regular expression contains an unclosed bracket expression.",
        ),
        ("(", 3691, "Mismatched parenthesis in regular expression."),
        (
            "a{4,2}",
            3693,
            "The maximum is less than the minumum in a {min,max} interval.",
        ),
    ] {
        let sql = format!("SELECT regexp_like('abc', '{pattern}')");
        let expected = (errno, "HY000".into(), message.into());
        assert_eq!(err_of(&mut stream, &sql), expected, "{sql}");

        send_prepare(&mut stream, &sql);
        let (id, columns, params) = read_prepare_ok(&mut stream);
        assert_eq!((columns, params), (1, 0));
        let mut execute = vec![0x17];
        execute.extend_from_slice(&id.to_le_bytes());
        execute.extend_from_slice(&[0, 1, 0, 0, 0]);
        write_packet(&mut stream, 0, &execute);
        assert_eq!(err_parts(&read_packet(&mut stream).1), expected, "{sql}");
    }
}
