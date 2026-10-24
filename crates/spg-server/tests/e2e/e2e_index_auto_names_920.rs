//! 9.2.0 — an index created without a name is named as PostgreSQL 18.6
//! names it: an expression as a select item over it would be. SPG named
//! `extract(…)`, `case`, `array[…]` and a cast `expr`, and an index on
//! `public.fv(n)` `j_public`; a partial index on a column took `expr`.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn an_unnamed_index_is_named_as_postgresql_names_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create function fv(x int) returns int language sql immutable as 'select x + 1'",
        "create table j (n int, d date, s text, t timestamp)",
        "create index on j (n)",
        "create index on j (n) where fv(n) > 0",
        "create index on j ((extract(year from d)))",
        "create index on j ((date_part('year', d)))",
        "create index on j ((n::text))",
        "create index on j ((s || n))",
        "create index on j ((case when n > 0 then 1 end))",
        "create index on j ((coalesce(n, 0)))",
        "create index on j (lower(s))",
        "create index on j ((lower(s)))",
        "create index on j ((n + 1))",
        "create index on j ((fv(n)))",
        "create index on j (public.fv(n))",
        "create index on j ((s::varchar(5)))",
        "create index on j ((substring(s from 1 for 2)))",
        "create index on j ((nullif(n, 0)))",
        "create index on j ((greatest(n, 1)))",
        "create index on j ((array[n]))",
        "create index on j (n, (n * 2), lower(s))",
        "create index on j ((t::date))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select indexname from pg_indexes where tablename = 'j' order by indexname"
        ),
        [
            "j_array_idx",
            "j_case_idx",
            "j_coalesce_idx",
            "j_date_part_idx",
            "j_expr_idx",
            "j_expr_idx1",
            "j_extract_idx",
            "j_fv_idx",
            "j_fv_idx1",
            "j_greatest_idx",
            "j_lower_idx",
            "j_lower_idx1",
            "j_n_expr_lower_idx",
            "j_n_idx",
            "j_n_idx1",
            "j_n_idx2",
            "j_nullif_idx",
            "j_s_idx",
            "j_substring_idx",
            "j_t_idx",
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

// A row constructor is of the pseudo-type record, which PostgreSQL 18.6
// refuses as an index key; cast to a composite type it is stored, and
// named as what it casts. SPG built the index on the bare row.
#[test]
fn a_bare_row_is_no_index_key() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table j (n int, s text)",
        "create type pr as (a int, b text)",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "create index on j ((row(n, s)))",
        "create index on j (((n, s)))",
        "create index on j (n, (row(n)))",
        "create index j_named on j ((row(n, s)))",
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            "42P16 column \"row\" has pseudo-type record",
            "{sql}"
        );
    }
    for sql in [
        "create index on j (((n, s)::pr))",
        "create index on j (((n + 1)::text))",
        "create index on j ((s::varchar(3)))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select indexname from pg_indexes where tablename = 'j' order by indexname"
        ),
        ["j_row_idx", "j_s_idx", "j_text_idx"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
