//! 9.2.0 — pgvector's `halfvec` by its own name, as PostgreSQL 18.6 with
//! pgvector 0.8 answers it. SPG knew the type only as `vector(n) USING
//! HALF`, so `halfvec(3)` was a syntax error and `'[1]'::halfvec` a type
//! that did not exist (9.1.0 alike); a dimension count of 0 or past 16000
//! was taken; and a half-precision value below 2^-14 was stored at half
//! its size.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use crate::e2e_zone_name_position_920::error;

#[test]
fn halfvec_is_a_type_of_its_own() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create extension if not exists vector",
        "create table hn (a halfvec(3), b halfvec, c vector(2))",
        "insert into hn values ('[1,2,3]', '[1.5]', '[1,2]')",
        "create table hn2 as select a from hn",
        "create view hv as select a, b::halfvec(1) as b1 from hn",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select a, b, pg_typeof(a), pg_typeof(b) from hn",
            &["[1,2,3]|[1.5]|halfvec|halfvec"][..],
        ),
        (
            "select attname, format_type(atttypid, atttypmod), atttypmod from pg_attribute \
             where attrelid = 'hn'::regclass and attnum > 0 order by attnum",
            &["a|halfvec(3)|3", "b|halfvec|-1", "c|vector(2)|2"],
        ),
        (
            "select column_name, data_type, udt_name from information_schema.columns \
             where table_name = 'hn' order by ordinal_position",
            &[
                "a|USER-DEFINED|halfvec",
                "b|USER-DEFINED|halfvec",
                "c|USER-DEFINED|vector",
            ],
        ),
        (
            "select typname, typmodin, typmodout from pg_type \
             where typname in ('halfvec', '_halfvec') order by 1",
            &[
                "_halfvec|halfvec_typmod_in|-",
                "halfvec|halfvec_typmod_in|-",
            ],
        ),
        (
            "select '[1,2]'::halfvec, pg_typeof('[1,2]'::halfvec), '[1,2]'::halfvec(2)",
            &["[1,2]|halfvec|[1,2]"],
        ),
        (
            "select c::halfvec, pg_typeof(c::halfvec), a::vector, pg_typeof(a::vector) from hn",
            &["[1,2]|halfvec|[1,2,3]|vector"],
        ),
        (
            "select '[1.1]'::vector::halfvec, '[1.1]'::halfvec::vector",
            &["[1.0996094]|[1.0996094]"],
        ),
        (
            "select pg_typeof(a + a), pg_typeof(sum(a)), a || b, pg_typeof(a || b) from hn group by a, b",
            &["halfvec|halfvec|[1,2,3,1.5]|halfvec"],
        ),
        (
            "select '[1,2]'::vector + '[1,2]'::halfvec, \
             pg_typeof('[1,2]'::vector + '[1,2]'::halfvec), \
             pg_typeof('[1,2]'::halfvec + '[1,2]'::vector), \
             '[1,2]'::halfvec || '[3]'::vector, '[1,2]'::halfvec + '[1,2]'",
            &["[2,4]|halfvec|halfvec|[1,2,3]|[2,4]"],
        ),
        (
            "select '[0.001,1]'::halfvec * '[0.001,1]'::halfvec",
            &["[1.013279e-06,1]"],
        ),
        (
            "select sum(v), avg(v), pg_typeof(avg(v)) \
             from (values ('[1,2]'::halfvec), ('[3,4]'::halfvec)) s(v)",
            &["[4,6]|[2,3]|halfvec"],
        ),
        (
            "select 'halfvec'::regtype, 'halfvec(3)'::regtype::text",
            &["halfvec|halfvec"],
        ),
        (
            "select format_type(atttypid, atttypmod) from pg_attribute \
             where attrelid = 'hn2'::regclass and attname = 'a'",
            &["halfvec(3)"],
        ),
        (
            "select pg_get_viewdef('hv'::regclass)",
            &[" SELECT a,\n    (b)::halfvec(1) AS b1\n   FROM hn;"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "select '[1,2]'::halfvec(3)",
            "22000 expected 3 dimensions, not 2",
        ),
        (
            "insert into hn (a) values ('[1,2]')",
            "22000 expected 3 dimensions, not 2",
        ),
        (
            "select '[1,2]'::halfvec(2)::halfvec(3)",
            "22000 expected 3 dimensions, not 2",
        ),
        (
            "select '[70000]'::vector::halfvec",
            "22003 \"70000\" is out of range for type halfvec",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
    // a literal read as a vector first is not where the halfvec failed
    assert_eq!(error(&mut s, "select '[70000]'::vector::halfvec").1, None);
}

#[test]
fn a_dimension_count_outside_1_to_16000_is_refused_at_the_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension if not exists vector");
    for (sql, want, at) in [
        (
            "select '[1]'::vector(0)",
            "22023 dimensions for type vector must be at least 1",
            15,
        ),
        (
            "select '[1]'::halfvec(0)",
            "22023 dimensions for type halfvec must be at least 1",
            15,
        ),
        (
            "select '[1]'::vector(-1)",
            "22023 dimensions for type vector must be at least 1",
            15,
        ),
        (
            "select '[1]'::vector(16001)",
            "22023 dimensions for type vector cannot exceed 16000",
            15,
        ),
        (
            "select '[1]'::halfvec(16001)",
            "22023 dimensions for type halfvec cannot exceed 16000",
            15,
        ),
        (
            "create table vz (v vector(0))",
            "22023 dimensions for type vector must be at least 1",
            20,
        ),
        (
            "create table vz (v halfvec(16001))",
            "22023 dimensions for type halfvec cannot exceed 16000",
            20,
        ),
        (
            "select '[1,2]'::vector(2.5)",
            "22P02 invalid input syntax for type integer: \"2.5\"",
            17,
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
        assert_eq!(error(&mut s, sql).1, Some(at), "{sql}");
    }
}

#[test]
fn a_halfvec_named_with_its_schema_is_the_built_in() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create extension if not exists vector",
        "set search_path = ''",
        "create table public.hq (a public.halfvec(3), b public.vector(2), c public.halfvec)",
        "insert into public.hq values ('[1,2,3]', '[1,2]', '[4]')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select a, b, c, '[1]'::public.halfvec, '[1,2]'::public.halfvec(2) from public.hq",
            &["[1,2,3]|[1,2]|[4]|[1]|[1,2]"][..],
        ),
        (
            "select attname, pg_catalog.format_type(atttypid, atttypmod) \
             from pg_catalog.pg_attribute \
             where attrelid = 'public.hq'::pg_catalog.regclass and attnum > 0 order by attnum",
            &[
                "a|public.halfvec(3)",
                "b|public.vector(2)",
                "c|public.halfvec",
            ],
        ),
        (
            "select pg_catalog.pg_typeof(a)::text, pg_catalog.pg_typeof(b)::text from public.hq",
            &["public.halfvec|public.vector"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_halfvec_reaches_clients_as_its_own_type() {
    use crate::e2e_pg_extended::{local_spawn, open, unique_tmpdir};
    use crate::e2e_user_type_params_920::{param_oids, run_binary};
    use crate::e2e_user_type_wire_920::{binary, simple, text, unhex};
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "create extension vector");
    simple(&mut s, "create table hw (id int, h halfvec(3))");
    simple(&mut s, "insert into hw values (1, '[1,2.5,-3]')");
    let (_, rows) = simple(&mut s, "select 'halfvec'::regtype::oid");
    let halfvec: u32 = text(&rows[0][0]).parse().unwrap();
    assert_eq!(simple(&mut s, "select h from hw").0, [halfvec]);
    // a vector beside a halfvec is described as the halfvec it becomes
    let mixed = "select '[1,2]'::vector + '[1,2]'::halfvec";
    assert_eq!(simple(&mut s, mixed).0, [halfvec]);
    // halfvec_send's bytes, measured on PostgreSQL 18.6 with pgvector 0.8
    let pg = unhex("000300003c004100c200");
    assert_eq!(binary(&mut s, "select h from hw"), [[Some(pg.clone())]]);
    let (_, rows) = simple(
        &mut s,
        "select halfvec_send(h), halfvec_send('[1,2.5,-3]'::vector) from hw",
    );
    assert_eq!(text(&rows[0][0]), "\\x000300003c004100c200");
    assert_eq!(text(&rows[0][1]), "\\x000300003c004100c200");
    // and a binary parameter comes back as it went
    let insert = "insert into hw (id, h) values (2, $1)";
    assert_eq!(param_oids(&mut s, insert), [halfvec]);
    run_binary(&mut s, &[pg]);
    let (_, rows) = simple(&mut s, "select h from hw where id = 2");
    assert_eq!(text(&rows[0][0]), "[1,2.5,-3]");
}
