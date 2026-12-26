use alloc::string::ToString;

use spg_sql::ast::Statement;
use spg_sql::lexer::Dialect;

use super::*;

mod every_field;

/// The MySQL port's grammar, for ORDER BY and LIMIT of an UPDATE or DELETE.
const MYSQL: Dialect = Dialect {
    backslash_escapes: true,
    speaks_mysql: true,
    ..Dialect::PG
};

fn text(field: &impl core::fmt::Debug) -> String {
    alloc::format!("{field:?}")
}

/// The statement as a query's body, without its WITH list.
fn body(sql: &str, dialect: Dialect) -> (CteBody, Vec<Cte>) {
    let parsed = spg_sql::parser::parse_statement_with(sql, dialect);
    let mut body = match parsed.unwrap_or_else(|e| panic!("{sql}: {e:?}")) {
        Statement::Select(s) => CteBody::Select(s),
        Statement::Insert(s) => CteBody::Insert(s.into()),
        Statement::Update(s) => CteBody::Update(s.into()),
        Statement::Delete(s) => CteBody::Delete(s.into()),
        Statement::Merge(s) => CteBody::Merge(s.into()),
        other => panic!("{other}"),
    };
    let ctes = core::mem::take(match &mut body {
        CteBody::Select(s) => &mut s.ctes,
        CteBody::Insert(s) => &mut s.ctes,
        CteBody::Update(s) => &mut s.ctes,
        CteBody::Delete(s) => &mut s.ctes,
        CteBody::Merge(s) => &mut s.ctes,
    });
    (body, ctes)
}

fn free<S: Scoped>(s: &mut S, any_case: bool) -> Vec<String> {
    let mut names = BTreeSet::new();
    free_names(s, any_case, &mut names);
    names.into_iter().collect()
}

fn renamed(sql: &str, old: &str) -> String {
    let mut parsed = spg_sql::parser::parse_statement(sql).unwrap();
    match &mut parsed {
        Statement::Select(s) => rename(s, old, "n"),
        Statement::Insert(s) => rename(s, old, "n"),
        Statement::Merge(s) => rename(s, old, "n"),
        other => panic!("{other}"),
    }
    parsed.to_string()
}

#[test]
fn free_names_are_those_no_inner_list_answers_for() {
    let nested = |list: &str| alloc::format!("SELECT (WITH {list} SELECT i FROM b) FROM t");
    for (sql, want) in [
        (
            nested("a AS (SELECT i FROM b), b AS (SELECT i FROM u)"),
            &["b", "t", "u"][..],
        ),
        (nested("b AS (SELECT i FROM b)"), &["b", "t"]),
        (nested("b AS (SELECT i FROM u)"), &["t", "u"]),
        (nested("B AS (SELECT i FROM u)"), &["t", "u"]),
        (
            nested(
                "RECURSIVE b AS (SELECT i FROM u UNION ALL SELECT i FROM b), a AS (SELECT i FROM b)",
            ),
            &["t", "u"],
        ),
        // a query of the list that is not there when it is read
        (
            nested("RECURSIVE a AS (SELECT i FROM b), b AS (SELECT i FROM u)"),
            &["b", "t", "u"],
        ),
        (
            String::from("SELECT 1 FROM public.b, t WHERE i IN (SELECT i FROM public.u)"),
            &["t"],
        ),
    ] {
        let Statement::Select(mut s) = spg_sql::parser::parse_statement(&sql).unwrap() else {
            panic!("{sql}");
        };
        assert_eq!(free(&mut s, false), want, "{sql}");
    }
}

#[test]
fn a_mysql_session_meets_a_name_in_any_case() {
    let sql = r#"SELECT (WITH "B" AS (SELECT i FROM u) SELECT i FROM b) FROM t"#;
    let Statement::Select(mut s) = spg_sql::parser::parse_statement(sql).unwrap() else {
        panic!("{sql}");
    };
    assert_eq!(free(&mut s, false), ["b", "t", "u"]);
    assert_eq!(free(&mut s, true), ["t", "u"]);
    let any_case = alloc::format!("{ANY_CASE}b");
    let read = r#"SELECT 1 FROM "B""#;
    assert_eq!(renamed(read, "b"), read);
    assert_eq!(renamed(read, &any_case), r#"SELECT 1 FROM n AS "B""#);
}

#[test]
fn a_read_says_whether_it_means_the_outer_name() {
    const O: Meant = Meant::Outside;
    const I: Meant = Meant::Inside;
    let source = |list: &str| alloc::format!("INSERT INTO t WITH {list} SELECT i FROM b");
    for (sql, want, in_any_case) in [
        (source("a AS (SELECT i FROM b)"), &[O, O][..], &[O, O][..]),
        (source("b AS (SELECT i FROM b)"), &[O, I], &[O, I]),
        (source("a AS (SELECT i FROM public.b)"), &[O], &[O]),
        // a query of the list that is not there when it is read
        (
            source("RECURSIVE a AS (SELECT i FROM b), b AS (SELECT 1 AS i)"),
            &[Meant::Ahead, I],
            // a MySQL session's list reads backwards only
            &[O, I],
        ),
        (source("a AS (SELECT i FROM \"B\")"), &[I, O], &[O, O]),
        (source("\"B\" AS (SELECT 1 AS i)"), &[O], &[I]),
        (
            String::from(
                "MERGE INTO b USING b ON b.i = (SELECT i FROM b) WHEN MATCHED THEN DELETE",
            ),
            &[O, O],
            &[O, O],
        ),
    ] {
        let (mut read, ctes) = body(&sql, Dialect::PG);
        assert!(ctes.is_empty(), "{sql}");
        for (any_case, want) in [(false, want), (true, in_any_case)] {
            let (mut means, mut places) = (Vec::new(), BTreeSet::new());
            reads(&mut read, "b", any_case, &mut |at, meant, _| {
                means.push(meant);
                places.insert(at);
            });
            assert_eq!(means, want, "{sql}, any case: {any_case}");
            assert_eq!(places.len(), want.len(), "{sql}: one address each");
        }
    }
}

#[test]
fn every_read_in_scope_moves_and_no_other() {
    for (read, moved) in [
        ("SELECT b.i FROM b", "SELECT b.i FROM n AS b"),
        ("SELECT 1 FROM b AS x", "SELECT 1 FROM n AS x"),
        ("SELECT 1 FROM public.b", "SELECT 1 FROM public.b"),
        ("SELECT 1 FROM \"B\"", "SELECT 1 FROM \"B\""),
        (
            "SELECT i FROM t LIMIT (SELECT i FROM b)",
            "SELECT i FROM t LIMIT (SELECT i FROM n AS b)",
        ),
        (
            "SELECT i FROM generate_series(1, (SELECT i FROM b)) AS g(i)",
            "SELECT i FROM generate_series(1, (SELECT i FROM n AS b)) AS g(i)",
        ),
        (
            "MERGE INTO b USING b ON b.i = 1 WHEN MATCHED THEN DELETE",
            "MERGE INTO b USING n AS b ON b.i = 1 WHEN MATCHED THEN DELETE",
        ),
        // a nested WITH: the bodies up to the query that takes the name
        (
            "WITH a AS (SELECT i FROM b), b AS (SELECT i FROM b) SELECT i FROM b",
            "WITH a AS (SELECT i FROM n AS b), b AS (SELECT i FROM n AS b) SELECT i FROM b",
        ),
        (
            "WITH RECURSIVE a AS (SELECT i FROM b), b AS (SELECT i FROM u UNION ALL SELECT i FROM b) SELECT i FROM b",
            "WITH RECURSIVE a AS (SELECT i FROM b), b AS (SELECT i FROM u UNION ALL SELECT i FROM b) SELECT i FROM b",
        ),
        (
            "WITH a AS (SELECT i FROM b) INSERT INTO b SELECT i FROM a, b",
            "WITH a AS (SELECT i FROM n AS b) INSERT INTO b SELECT i FROM a, n AS b",
        ),
        (
            "WITH b AS (SELECT 1 AS i) INSERT INTO t SELECT i FROM b",
            "WITH b AS (SELECT 1 AS i) INSERT INTO t SELECT i FROM b",
        ),
    ] {
        let plain = spg_sql::parser::parse_statement(moved).unwrap().to_string();
        assert_eq!(renamed(read, "b"), plain, "{read}");
    }
}
