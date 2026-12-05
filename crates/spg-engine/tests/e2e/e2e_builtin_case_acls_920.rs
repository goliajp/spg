//! 9.2.0 — a case function the collation answers is still the built-in
//! function, so a role the built-in's EXECUTE was revoked from is refused
//! it, as on PostgreSQL 18.6: in a database created under `C`, under an
//! explicit `COLLATE "C"` and under an ICU collation, called directly and
//! through a view, whose body is not checked before it runs. A regular
//! expression call under `C` folds case through the built-in itself.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_case_function_the_collation_answers_is_still_refused() {
    let mut cases: Vec<(String, String)> = [
        ("create role rx login", "CREATE ROLE"),
        ("create table tt (a text)", "CREATE TABLE"),
        ("insert into tt values ('x')", "INSERT 0 1"),
    ]
    .iter()
    .map(|(s, w)| (s.to_string(), w.to_string()))
    .collect();
    let calls = [
        ("upper", "upper(text)", "upper(a)"),
        ("lower", "lower(text)", "lower(a)"),
        ("initcap", "initcap(text)", "initcap(a)"),
        ("upper", "upper(text)", "upper(a collate \"C\")"),
        ("lower", "lower(text)", "lower(a collate \"C\")"),
        ("initcap", "initcap(text)", "initcap(a collate \"C\")"),
        ("upper", "upper(text)", "upper(a collate \"und-x-icu\")"),
        (
            "regexp_like",
            "regexp_like(text, text, text)",
            "regexp_like(a, 'X', 'i')",
        ),
        (
            "regexp_like",
            "regexp_like(text, text, text)",
            "regexp_like(a collate \"C\", 'X', 'i')",
        ),
    ];
    let mut push = |s: String, w: &str| cases.push((s, w.to_string()));
    for (i, (_, sig, call)) in calls.iter().enumerate() {
        push(
            format!("create view v{i} as select {call} from tt"),
            "CREATE VIEW",
        );
        push(
            format!("create view w{i} as select a from tt where {call} is not null"),
            "CREATE VIEW",
        );
        push(format!("grant select on tt, v{i}, w{i} to rx"), "GRANT");
        push(
            format!("revoke execute on function {sig} from public"),
            "REVOKE",
        );
    }
    push("set role rx".to_string(), "SET");
    for (i, (name, _, call)) in calls.iter().enumerate() {
        let refused = format!("ERROR:  permission denied for function {name}");
        push(format!("select {call} from tt"), &refused);
        push(format!("select * from v{i}"), &refused);
        push(format!("select * from w{i}"), &refused);
    }
    push("reset role".to_string(), "RESET");
    // the owner still reads every view
    for (i, _) in calls.iter().enumerate() {
        push(format!("select count(*) from v{i}"), "1");
    }
    let cases: Vec<(&str, &str)> = cases.iter().map(|(s, w)| (&**s, &**w)).collect();
    check(&cases);
}
