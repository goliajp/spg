//! 9.2.0 — MySQL writes a CHECK constraint back in SHOW CREATE TABLE and
//! `information_schema.check_constraints` in its own form (every operation
//! in parentheses, columns in backquotes as declared, `_utf8mb4'x'`,
//! `in (1,2)`, `NOT` of a comparison as the opposite comparison, REGEXP as
//! `regexp_like`), and SPG now does too; SPG wrote no CHECK at all, and the
//! view listed PostgreSQL's text. A CHECK using MySQL's `DIV`, `XOR` or a
//! MySQL collation name could not be read back, so every INSERT into its
//! table failed with 1064; it is enforced now.

use spg_engine::{Engine, QueryResult};

fn text(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => panic!("{other:?}"),
    }
}

/// Each CHECK as written, and the clause MySQL 9.7 lists in
/// `information_schema.check_constraints` for it.
const CLAUSES: &[(&str, &str)] = &[
    ("a > 0", "(`a` > 0)"),
    ("(a > 0) is true", "((`a` > 0) is true)"),
    ("coalesce(a, null) <> 0", "(coalesce(`a`,NULL) <> 0)"),
    ("(a > 0) is not false", "((`a` > 0) is not false)"),
    ("a >= -5", "(`a` >= -(5))"),
    ("a + b * 2 >= c", "((`a` + (`b` * 2)) >= `c`)"),
    ("a - b / 2 < 1.5", "((`a` - (`b` / 2)) < 1.5)"),
    ("a % 3 = 0", "((`a` % 3) = 0)"),
    ("a div 2 = 1", "((`a` DIV 2) = 1)"),
    ("not (a > 0)", "(`a` <= 0)"),
    (
        "a > 0 and b > 0 or c > 0",
        "(((`a` > 0) and (`b` > 0)) or (`c` > 0))",
    ),
    (
        "a > 0 and (b > 0 or c > 0)",
        "((`a` > 0) and ((`b` > 0) or (`c` > 0)))",
    ),
    (
        "a is null or b is not null",
        "((`a` is null) or (`b` is not null))",
    ),
    ("a in (1, 2, 3)", "(`a` in (1,2,3))"),
    ("a not in (4, 5)", "(`a` not in (4,5))"),
    ("s like 'a%'", "(`s` like _utf8mb4\\'a%\\')"),
    ("s not like '%b'", "(not((`s` like _utf8mb4\\'%b\\')))"),
    ("s <> 'x'", "(`s` <> _utf8mb4\\'x\\')"),
    ("s = 'it''s'", "(`s` = _utf8mb4\\'it\\\\\\'s\\')"),
    ("s = \"dq\"", "(`s` = _utf8mb4\\'dq\\')"),
    ("length(s) < 10", "(length(`s`) < 10)"),
    ("upper(s) = 'X'", "(upper(`s`) = _utf8mb4\\'X\\')"),
    (
        "concat(s, 'a') <> 'b'",
        "(concat(`s`,_utf8mb4\\'a\\') <> _utf8mb4\\'b\\')",
    ),
    ("coalesce(a, 0) > 1", "(coalesce(`a`,0) > 1)"),
    (
        "case when a > 0 then 1 else 0 end = 1",
        "((case when (`a` > 0) then 1 else 0 end) = 1)",
    ),
    ("a <=> b", "(`a` <=> `b`)"),
    ("s regexp '^a'", "regexp_like(`s`,_utf8mb4\\'^a\\')"),
    ("-a < 0", "(-(`a`) < 0)"),
    ("a != b", "(`a` <> `b`)"),
    ("abs(a) < 5", "(abs(`a`) < 5)"),
    ("a > 0 xor b > 0", "((`a` > 0) xor (`b` > 0))"),
    (
        "s collate utf8mb4_bin = 'x'",
        "((`s` collate utf8mb4_bin) = _utf8mb4\\'x\\')",
    ),
    (
        "cast(a as char) <> 'z'",
        "(cast(`a` as char charset utf8mb4) <> _utf8mb4\\'z\\')",
    ),
    ("a = true", "(`a` = true)"),
];

#[test]
fn a_check_clause_reads_back_as_mysql_writes_it() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    let mut wrong = Vec::new();
    for (i, (check, want)) in CLAUSES.iter().enumerate() {
        e.execute(&format!(
            "create table t{i} (a int, b int, c int, s varchar(20), constraint k{i} check ({check}))"
        ))
        .unwrap_or_else(|err| panic!("{check}: {err}"));
        let got = text(
            &mut e,
            &format!(
                "select check_clause from information_schema.check_constraints where constraint_name = 'k{i}'"
            ),
        );
        if got != *want {
            wrong.push(format!("{check}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn show_create_table_writes_its_checks() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table P (Id int primary key, U int, constraint Ck check (U > 0))",
        "create table z (a int check (a > 0), b varchar(5), p int, constraint cb check (b <> 'it''s'), \
         constraint fz foreign key (p) references P (Id), check (a in (1,2)))",
    ] {
        e.execute(sql).unwrap();
    }
    let ddl = text(&mut e, "show create table z");
    let tail = "  CONSTRAINT `fz` FOREIGN KEY (`p`) REFERENCES `p` (`Id`),\n  \
                CONSTRAINT `cb` CHECK ((`b` <> _utf8mb4'it\\'s')),\n  \
                CONSTRAINT `z_chk_1` CHECK ((`a` > 0)),\n  \
                CONSTRAINT `z_chk_2` CHECK ((`a` in (1,2)))\n)";
    assert!(ddl.contains(tail), "{ddl}");
    let ddl = text(&mut e, "show create table P");
    assert!(ddl.starts_with("P CREATE TABLE `p`"), "{ddl}");
    assert!(ddl.contains("CONSTRAINT `Ck` CHECK ((`U` > 0))"), "{ddl}");
}

#[test]
fn a_check_with_mysqls_operators_is_enforced() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table d (a int, b int, s varchar(5), check (a div 2 = 1), \
         check (a > 0 xor b > 0), check (s collate utf8mb4_bin <> 'x'))",
        "insert into d values (2, 0, 'y')",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    for bad in [
        "insert into d values (4, 0, 'y')",
        "insert into d values (2, 1, 'y')",
        "insert into d values (2, 0, 'x')",
    ] {
        let err = e.execute(bad).unwrap_err().to_string();
        assert!(err.contains("check constraint"), "{bad}: {err}");
    }
}
