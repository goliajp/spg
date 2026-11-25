//! 9.2.0 — a COPY FROM row that fails says which row, and which cell.
//!
//! Every COPY refusal arrived without a CONTEXT, so a client loading a
//! thousand lines learned that one was wrong and not which. PostgreSQL
//! 18.6 names the line and, when one value would not convert, the column
//! and the value, or the column whose domain refuses a NULL; otherwise the
//! line as it was read.

use crate::common;
use crate::e2e_copy_903::{open, run};

#[test]
fn a_failing_row_is_named() {
    let dir = common::tmp_base().join(format!("spg-e2e-copy-context-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE cs (a int, v int)",
        "CREATE TABLE cn (a int NOT NULL)",
        "CREATE DOMAIN dn AS int NOT NULL",
        "CREATE TABLE cd (a int, v dn)",
    ] {
        assert!(run(&mut s, sql, "").error.is_none(), "{sql}");
    }
    for (sql, input, error, context) in [
        (
            "COPY cs FROM STDIN",
            "1\tabc\n",
            "22P02: invalid input syntax for type integer: \"abc\"",
            "COPY cs, line 1, column v: \"abc\"",
        ),
        (
            "COPY cs FROM STDIN",
            "1\t2\n3\n",
            "22P04: missing data for column \"v\"",
            "COPY cs, line 2: \"3\"",
        ),
        (
            "COPY cs FROM STDIN (FORMAT csv)",
            "1,2\nx,3\n",
            "22P02: invalid input syntax for type integer: \"x\"",
            "COPY cs, line 2, column a: \"x\"",
        ),
        (
            "COPY cs FROM STDIN",
            "1\t2\t3\n",
            "22P04: extra data after last expected column",
            "COPY cs, line 1: \"1\t2\t3\"",
        ),
        (
            "COPY cs FROM STDIN (FORMAT csv)",
            "1,2,3\n",
            "22P04: extra data after last expected column",
            "COPY cs, line 1: \"1,2,3\"",
        ),
        (
            "COPY cn FROM STDIN",
            "\\N\n",
            "23502: null value in column \"a\" of relation \"cn\" violates not-null constraint",
            "COPY cn, line 1: \"\\N\"",
        ),
        (
            "COPY cd FROM STDIN",
            "1\t\\N\n",
            "23502: domain dn does not allow null values",
            "COPY cd, line 1, column v: null input",
        ),
    ] {
        let r = run(&mut s, sql, input);
        assert_eq!(
            (r.error.as_deref(), r.context.as_deref()),
            (Some(error), Some(context)),
            "{sql} {input:?}"
        );
    }
}
