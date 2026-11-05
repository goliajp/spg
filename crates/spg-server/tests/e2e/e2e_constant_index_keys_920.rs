//! 9.2.0 — an index key may be an expression over no column, as
//! PostgreSQL 18.6 allows: `create index on j ((1 + 1))` was refused at
//! the parser, `expression index key must reference at least one column`.
//! A unique one holds the table to one row. An expression key prints as
//! PostgreSQL prints it, in a definition and in a key's DETAIL: a pair of
//! parentheses of its own unless it is a call, constants typed.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_key_may_read_no_column() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table j (n int, s text)",
        "insert into j values (1, 'a')",
        "create index on j ((1 + 1))",
        "create unique index ju on j ((1))",
        "create index on j (n, (1))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "insert into j values (2, 'b')"),
        (
            "23505 duplicate key value violates unique constraint \"ju\"".into(),
            "Key ((1))=(1) already exists.".into()
        )
    );
    assert_eq!(
        err_detail(&mut s, "create index on j ((now()))").0,
        "42P17 functions in index expression must be marked IMMUTABLE"
    );
    ok(&mut s, "drop index ju");
    ok(&mut s, "insert into j values (2, 'b')");
    assert_eq!(ok(&mut s, "select count(*) from j"), ["2"]);
    assert_eq!(
        ok(
            &mut s,
            "select indexname from pg_indexes where tablename = 'j' order by indexname"
        ),
        ["j_expr_idx", "j_n_expr_idx"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select indkey from pg_index where indexrelid = 'j_expr_idx'::regclass"
        ),
        ["0"]
    );
    // an index that reads no column leaves an update of `n` heap-only, so
    // the version it replaced enters no index built after in the transaction
    for sql in [
        "create table x (n int, m int)",
        "insert into x values (1, 1), (0, 0)",
        "create index on x ((1))",
        "begin",
        "update x set n = 2 where n = 0",
        "create index on x ((10 / n))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "select n from x where 10 / n = 5"), ["2"]);
    ok(&mut s, "rollback");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_expression_key_prints_as_postgresql_prints_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table j (n int, s text, d date)",
        "create index i1 on j ((1))",
        "create index i10 on j (n, (1))",
        "create index i2 on j ((1 + 1))",
        "create index i4 on j ((extract(year from d)))",
        "create index i5 on j ((coalesce(n, 0)))",
        "create index i6 on j ((n::text))",
        "create index i7 on j (lower(s))",
        "create index i8 on j ((n is null))",
        "create index i9 on j ((-n))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select indexdef, pg_get_indexdef(indexname::regclass, 0, true) \
             from pg_indexes where tablename = 'j' order by indexname"
        ),
        [
            "CREATE INDEX i1 ON public.j USING btree ((1))|CREATE INDEX i1 ON j USING btree ((1))",
            "CREATE INDEX i10 ON public.j USING btree (n, (1))|CREATE INDEX i10 ON j USING btree (n, (1))",
            "CREATE INDEX i2 ON public.j USING btree (((1 + 1)))|CREATE INDEX i2 ON j USING btree ((1 + 1))",
            "CREATE INDEX i4 ON public.j USING btree (EXTRACT(year FROM d))|CREATE INDEX i4 ON j USING btree (EXTRACT(year FROM d))",
            "CREATE INDEX i5 ON public.j USING btree (COALESCE(n, 0))|CREATE INDEX i5 ON j USING btree (COALESCE(n, 0))",
            "CREATE INDEX i6 ON public.j USING btree (((n)::text))|CREATE INDEX i6 ON j USING btree ((n::text))",
            "CREATE INDEX i7 ON public.j USING btree (lower(s))|CREATE INDEX i7 ON j USING btree (lower(s))",
            "CREATE INDEX i8 ON public.j USING btree (((n IS NULL)))|CREATE INDEX i8 ON j USING btree ((n IS NULL))",
            "CREATE INDEX i9 ON public.j USING btree (((- n)))|CREATE INDEX i9 ON j USING btree ((- n))",
        ]
    );
    // a unique expression key's DETAIL prints it the same way
    for sql in [
        "create table u (s text, n int)",
        "create unique index u2 on u ((s || 'x'))",
        "insert into u values ('a', 1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "insert into u values ('a', 2)").1,
        "Key ((s || 'x'::text))=(ax) already exists."
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

// A key is a column, a call or a parenthesised expression, as PostgreSQL's
// grammar has it; anything else is a syntax error at its first token that
// is none of them. SPG took `(id + 1)` and `(id::text)` as keys.
#[test]
fn a_key_is_a_column_a_call_or_parenthesised() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "create table t (id int, s text)");
    for (sql, near) in [
        ("create index i1 on t (1 + 1)", "1"),
        ("create index i2 on t (id + 1)", "+"),
        ("create index i5 on t (id::text)", "::"),
        ("create index i6 on t (1)", "1"),
        ("create index i7 on t ('a')", "'a'"),
        ("create index i8 on t (id, id + 1)", "+"),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42601 syntax error at or near \"{near}\""),
            "{sql}"
        );
    }
    assert_eq!(
        err_detail(&mut s, "create index i9 on t (select)").0,
        "42601 syntax error at or near \"select\""
    );
    for sql in [
        "create index i3 on t (lower(s))",
        "create index i4 on t (s collate \"C\")",
        "create index i10 on t (cast(id as text))",
    ] {
        ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

// A keyword PostgreSQL leaves unreserved names a column in a key as it does
// anywhere else: sentori's `(project_id, release, environment)` was a syntax
// error at `release`.
#[test]
fn a_key_may_be_a_column_named_by_an_unreserved_keyword() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table s (a int, release text, environment text, \"index\" int, values int, show int)",
        "create index s_rel on s (release)",
        "create index s_mix on s (a, release, environment)",
        "create index s_kw on s (index, values desc, show)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select indexdef from pg_indexes where tablename = 's' order by indexname"
        ),
        [
            "CREATE INDEX s_kw ON public.s USING btree (index, \"values\" DESC, show)",
            "CREATE INDEX s_mix ON public.s USING btree (a, release, environment)",
            "CREATE INDEX s_rel ON public.s USING btree (release)",
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
