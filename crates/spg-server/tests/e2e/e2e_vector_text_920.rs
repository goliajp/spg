//! 9.2.0 — a vector's text form as pgvector 0.8 on PostgreSQL 18.6 reads and
//! writes it. SPG printed every digit (`3e38` as 39 of them, 9.1.0 alike),
//! took `[]`, `[nan]` and `[1e40]` (as infinity), refused `[0x10]` and
//! `[1e-50]`, and refused a malformed one in its own words with no position.

use crate::common;
use crate::e2e_copy_query_to_stdout_round94::copy_out;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use crate::e2e_zone_name_position_920::error;

#[test]
fn a_vector_reads_and_prints_as_pgvectors() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create extension if not exists vector",
        "create table vo (id int, v vector, h vector(2) using half)",
        "insert into vo values (1, '[1e-5,123456789]', '[0.1,0.2]'), (2, '[3e38,0.1]', '[1e-10,65519]')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "select v, h, v::text from vo order by id"),
        [
            "[1e-05,1.2345679e+08]|[0.099975586,0.19995117]|[1e-05,1.2345679e+08]",
            "[3e+38,0.1]|[0,65504]|[3e+38,0.1]",
        ]
    );
    assert_eq!(
        copy_out(&mut s, "copy vo (v, h) to stdout"),
        "[1e-05,1.2345679e+08]\t[0.099975586,0.19995117]\n[3e+38,0.1]\t[0,65504]\n"
    );
    for (text, want) in [
        (" [1, 2] ", "[1,2]"),
        ("[+1]", "[1]"),
        ("[.5]", "[0.5]"),
        ("[1e-50]", "[0]"),
        ("[0x10]", "[16]"),
        ("[-0]", "[-0]"),
        ("[ 1e3 ]", "[1000]"),
        ("[1.0000001]", "[1.0000001]"),
    ] {
        assert_eq!(
            ok(&mut s, &format!("select '{text}'::vector")),
            [want],
            "{text}"
        );
    }
}

#[test]
fn a_malformed_vector_is_refused_as_pgvector_refuses_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension if not exists vector");
    ok(&mut s, "create table ho (h vector(2) using half)");
    let start_must = "Vector contents must start with \"[\".";
    for (text, code, detail) in [
        ("[]", "22000 vector must have at least 1 dimension", ""),
        ("[  ]", "22000 vector must have at least 1 dimension", ""),
        ("[nan]", "22000 NaN not allowed in vector", ""),
        ("[inf]", "22000 infinite value not allowed in vector", ""),
        (
            "[1,,2]",
            "22P02 invalid input syntax for type vector: \"[1,,2]\"",
            "",
        ),
        (
            "[1,]",
            "22P02 invalid input syntax for type vector: \"[1,]\"",
            "",
        ),
        (
            "[1,2",
            "22P02 invalid input syntax for type vector: \"[1,2\"",
            "",
        ),
        (
            "[1,2] x",
            "22P02 invalid input syntax for type vector: \"[1,2] x\"",
            "Junk after closing right brace.",
        ),
        (
            "[ 1e40]",
            "22003 \"1e40\" is out of range for type vector",
            "",
        ),
        (
            "[1, -1e40 ]",
            "22003 \"-1e40\" is out of range for type vector",
            "",
        ),
        (
            "[3.4028236e38]",
            "22003 \"3.4028236e38\" is out of range for type vector",
            "",
        ),
        (
            "abc",
            "22P02 invalid input syntax for type vector: \"abc\"",
            start_must,
        ),
        (
            "",
            "22P02 invalid input syntax for type vector: \"\"",
            start_must,
        ),
    ] {
        let sql = format!("select '{text}'::vector");
        assert_eq!(
            err_detail(&mut s, &sql),
            (code.to_string(), detail.to_string()),
            "{sql}"
        );
        assert_eq!(error(&mut s, &sql).1, Some(8), "{sql}");
    }
    for (sql, want, at) in [
        (
            "select 'x', '[1,2]'::vector + '[1,[3]'::vector",
            "22P02 invalid input syntax for type vector: \"[1,[3]\"",
            31,
        ),
        (
            "insert into ho values ('[70000,1]')",
            "22003 \"70000\" is out of range for type halfvec",
            24,
        ),
        (
            "insert into ho values ('[nan,1]')",
            "22000 NaN not allowed in halfvec",
            24,
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
        assert_eq!(error(&mut s, sql).1, Some(at), "{sql}");
    }
    assert_eq!(
        err_detail(
            &mut s,
            "select ('[' || repeat('1,', 16000) || '1]')::vector"
        )
        .0,
        "54000 vector cannot have more than 16000 dimensions"
    );
}
