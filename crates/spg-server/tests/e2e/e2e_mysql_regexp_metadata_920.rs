use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

#[test]
fn mysql_regexp_mixed_strings_report_the_operand_collations() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "regex_chars");
    exec_ok(&mut s, "SET NAMES latin1");
    exec_ok(
        &mut s,
        "CREATE TABLE t (c varchar(9) COLLATE utf8mb4_bin, b varbinary(9))",
    );
    exec_ok(&mut s, "INSERT INTO t VALUES ('abc', X'616263')");
    for (sql, name, a, b) in [
        (
            "SELECT 'abc' REGEXP BINARY 'B'",
            "regexp_like",
            "latin1_swedish_ci",
            "binary",
        ),
        (
            "SELECT regexp_instr(c, X'62') FROM t",
            "regexp_instr",
            "utf8mb4_bin",
            "binary",
        ),
        (
            "SELECT regexp_substr(b, 'b') FROM t",
            "regexp_substr",
            "binary",
            "latin1_swedish_ci",
        ),
        (
            "SELECT regexp_replace(c, 'b', X'58') FROM t",
            "regexp_replace",
            "utf8mb4_bin",
            "binary",
        ),
    ] {
        let want = format!(
            "Character set '{a}' cannot be used in conjunction with '{b}' in call to {name}."
        );
        assert_eq!(err_of(&mut s, sql), (3995, "HY000".into(), want), "{sql}");
    }
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT regexp_like(b, BINARY 'b'), regexp_instr(c, 'b'), regexp_like(NULL, X'62') FROM t",
        ),
        [vec![Some("1".into()), Some("2".into()), None]]
    );
}
