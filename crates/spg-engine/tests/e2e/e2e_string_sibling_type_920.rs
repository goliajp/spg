//! The type of a CASE or COALESCE over string types of different kinds.
//! PostgreSQL resolves it in order, a CASE's ELSE first: the first input's
//! type stands, but a varchar or char gives way to a later name, and a char
//! value read as another string type loses its trailing blanks. Every
//! expected value is PostgreSQL 18.6's answer to the same statement.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => {
            let cells: Vec<String> = rows[0]
                .values
                .iter()
                .map(spg_engine::eval::value_to_text)
                .collect();
            cells.join("|")
        }
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn constants_resolve_in_postgresql_order() {
    let mut e = Engine::new();
    for (expr, want) in [
        ("case when true then 'a'::text else 'b'::name end", "name"),
        ("case when true then 'a'::name else 'b'::text end", "text"),
        ("coalesce('a'::name, 'b'::text)", "name"),
        ("coalesce('a'::text, 'b'::name)", "text"),
        (
            "case when true then 'a'::name else 'b'::varchar end",
            "name",
        ),
        (
            "case when true then 'a'::varchar else 'b'::name end",
            "name",
        ),
        ("greatest('a'::name, 'b'::text)", "name"),
        (
            "case when true then 'a'::char(2) else 'b'::text end",
            "text",
        ),
        (
            "case when true then 'a'::text else 'b'::char(2) end",
            "character",
        ),
        (
            "case when true then 'a'::char(2) else 'b'::varchar end",
            "character varying",
        ),
        ("coalesce('a'::char(2), 'b'::name, 'c'::text)", "name"),
    ] {
        assert_eq!(
            one(&mut e, &format!("select pg_typeof({expr})")),
            want,
            "{expr}"
        );
    }
    assert_eq!(
        one(
            &mut e,
            "select octet_length(coalesce('a '::char(3), 'b'::name)::text), \
             octet_length(case when true then 'a '::char(3) else 'x'::varchar end), \
             octet_length(case when true then 'a '::char(3) else 'x' end)"
        ),
        "1|1|3"
    );
}

#[test]
fn columns_resolve_as_constants_do() {
    let mut e = Engine::new();
    e.execute("create table sx (n name, t text, v varchar(4), c char(3))")
        .unwrap();
    e.execute("insert into sx values ('nn', 'tt', 'vv', 'c ')")
        .unwrap();
    assert_eq!(
        one(
            &mut e,
            "select pg_typeof(case when n = 'nn' then t else n end), \
             pg_typeof(case when n = 'nn' then n else v end), pg_typeof(coalesce(c, n, t)), \
             octet_length(coalesce(c, n)::text), pg_typeof(case when t = 'tt' then c else t end), \
             octet_length(case when t = 'tt' then c else v end), \
             pg_typeof(case when t = 'tt' then c else 'x' end), \
             octet_length(case when t = 'tt' then c else 'x' end), pg_typeof(coalesce(t, n)) \
             from sx"
        ),
        "name|name|name|1|text|1|character|3|text"
    );
    // a filter and an aggregate's argument, evaluated per row
    for sql in [
        "select count(*) from sx where octet_length(case when t = 'tt' then c else v end) = 1",
        "select sum(octet_length(case when t = 'tt' then c else v end)) from sx",
        "select count(*) from sx where (case when t = 'tt' then c else v end) || '!' = 'c!'",
    ] {
        assert_eq!(one(&mut e, sql), "1", "{sql}");
    }
}
