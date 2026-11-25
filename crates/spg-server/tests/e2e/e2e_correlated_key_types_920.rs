//! 9.2.0 — a correlated subquery whose inner and outer columns have different
//! types matches the values `=` calls equal: an integer of any width, a
//! numeric, a float, and an `oid` against a reg value. The batched paths
//! keyed each side by its own type and found nothing. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

/// A scalar subquery over columns of different numeric and string types.
#[test]
fn a_scalar_subquery_matches_across_types() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create temp table o (i int, s smallint, b bigint, n numeric, t text, v varchar(5), c char(3), f float8, d date, ts timestamp, f4 real)",
                "",
            ),
            (
                "insert into o values (1, 1, 1, 1, 'a', 'a', 'a', 1, '2020-01-01', '2020-01-01', 1)",
                "",
            ),
            (
                "create temp table q (i int, b bigint, n numeric, t text, ts timestamptz, f float8)",
                "",
            ),
            (
                "insert into q values (1, 1, 1.0, 'a', '2020-01-01', 1), (2, 2, 2, 'b', '2020-01-02', 2)",
                "",
            ),
            (
                "select (select count(*) from q where q.b = o.i), (select count(*) from q where q.i = o.b), (select count(*) from q where q.i = o.s), (select count(*) from q where q.n = o.i), (select count(*) from q where q.i = o.n) from o",
                "1|1|1|1|1",
            ),
            (
                "select (select count(*) from q where q.t = o.v), (select count(*) from q where q.t = o.c), (select count(*) from q where q.f = o.i), (select count(*) from q where q.f = o.f4), (select count(*) from q where q.ts = o.d), (select count(*) from q where q.ts = o.ts) from o",
                "1|1|1|1|1|1",
            ),
            (
                "select (select max(q.t) from q where q.b = o.i), (select max(q.t) from q where q.n = o.i) from o",
                "a|a",
            ),
        ],
    );
}

/// A scalar subquery correlating an `oid` column with a `regproc` one, in each shape.
#[test]
fn a_scalar_subquery_matches_an_oid_to_a_reg_value() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create temp table r (f regproc, o oid)", ""),
            ("insert into r values ('boolin', 1242)", ""),
            ("create temp table q (k oid)", ""),
            ("insert into q values (1242), (1259), (23)", ""),
            (
                "select (select count(*) from q where q.k = r.f) from r",
                "1",
            ),
            (
                "select (select count(*) from q where q.k = r.f) from r order by 1",
                "1",
            ),
            (
                "select (select count(*) from q where q.k = r.f) c, r2.o from r, r r2",
                "1|1242",
            ),
            (
                "select (select max(k) from q where q.k = r.f) from r",
                "1242",
            ),
            (
                "select (select count(*) from q where q.k = r.f::oid) from r",
                "1",
            ),
            (
                "select (select count(*) from q where q.k + 0 = r.f) from r",
                "ERROR:  42883: operator does not exist: oid + integer",
            ),
            (
                "select (select count(*) from q where r.f = q.k) from r",
                "1",
            ),
            (
                "select (select count(*) from (select k from q) q2 where q2.k = r.f) from r",
                "1",
            ),
        ],
    );
}

/// Every reg type against an `oid`, in a scalar subquery and an EXISTS.
#[test]
fn every_reg_type_matches_its_oid() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create temp table r (f regproc, c regclass, ty regtype, o oid)",
                "",
            ),
            (
                "insert into r values ('boolin', 'pg_class', 'int4', 1242)",
                "",
            ),
            ("create temp table q (k oid)", ""),
            ("insert into q values (1242), (1259), (23)", ""),
            (
                "select (select count(*) from q where q.k = r.f), (select count(*) from q where q.k = r.c), (select count(*) from q where q.k = r.ty), (select count(*) from q where q.k = r.o) from r",
                "1|1|1|1",
            ),
            (
                "select (select count(*) from pg_proc p where p.oid = r.f), (select count(*) from pg_class p where p.oid = r.c), (select count(*) from pg_type p where p.oid = r.ty) from r",
                "1|1|1",
            ),
            (
                "select (select count(*) from q where r.f = q.k) from r",
                "1",
            ),
            (
                "select count(*) from r where exists (select 1 from q where q.k = r.f) or r.o = 0",
                "1",
            ),
        ],
    );
}

/// EXISTS and IN beside another condition, over different numeric types and a reg value.
#[test]
fn exists_beside_another_condition_matches_across_types() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create temp table o (i int, b bigint, n numeric, f float8, r regproc, z int)",
                "",
            ),
            (
                "insert into o values (1, 1, 1, 1, 'boolin', 0), (5, 5, 5, 5, 'boolout', 0)",
                "",
            ),
            ("create temp table q (i int, b bigint, k oid)", ""),
            ("insert into q values (1, 1, 1242), (2, 2, 9)", ""),
            (
                "select count(*) from o where exists (select 1 from q where q.b = o.i) or o.z = 7",
                "1",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.i = o.b) or o.z = 7",
                "1",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.i = o.n) or o.z = 7",
                "1",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.i = o.f) or o.z = 7",
                "1",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.k = o.r) or o.z = 7",
                "1",
            ),
            (
                "select count(*) from o where not exists (select 1 from q where q.k = o.r) or o.z = 7",
                "1",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.k = o.r)",
                "1",
            ),
            (
                "select count(*) from o where o.i in (select q.b from q) or o.z = 7",
                "1",
            ),
            (
                "select count(*) from o where o.r in (select q.k from q) or o.z = 7",
                "1",
            ),
            (
                "select o.i, exists (select 1 from q where q.k = o.r) from o order by 1",
                "1|t\n5|f",
            ),
        ],
    );
}

/// `NOT EXISTS` against a catalog's reg columns, alone and beside another condition.
#[test]
fn not_exists_over_catalog_reg_columns() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select count(*) from pg_type t where not exists (select 1 from pg_proc p where p.oid = t.typinput)",
                "0",
            ),
            (
                "select count(*) from pg_type t where not exists (select 1 from pg_proc p where p.oid = t.typreceive)",
                "20",
            ),
            (
                "select count(*) from pg_type t where not exists (select 1 from pg_proc p where p.oid = t.typinput) or not exists (select 1 from pg_proc p where p.oid = t.typreceive)",
                "20",
            ),
            (
                "select count(*) from pg_type t where not exists (select 1 from pg_proc p where p.oid = t.typinput) or t.typlen = -100",
                "0",
            ),
            (
                "select count(*) from pg_type t where t.typlen = -100 or not exists (select 1 from pg_proc p where p.oid = t.typreceive)",
                "20",
            ),
            (
                "select count(*) from pg_type t where not exists (select 1 from pg_proc p where p.oid = t.typreceive::oid) or not exists (select 1 from pg_proc p where p.oid = t.typinput::oid)",
                "20",
            ),
        ],
    );
}

/// A float against an exact number compares as float8, in either direction:
/// `9007199254740993::bigint` equals `9007199254740992::float8`, and a
/// numeric with more digits than a float holds equals the float it rounds to.
#[test]
fn a_float_against_an_exact_number_compares_as_float8() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create temp table o (b bigint, n numeric, f float8, r real)",
                "",
            ),
            (
                "insert into o values (9007199254740993, 0.1000000000000000055511151231257827, 0.1, 0.1), (1, 1, 1, 1), (3, 2.5, 2.5, 2.5)",
                "",
            ),
            (
                "create temp table q (b bigint, n numeric, f float8, r real)",
                "",
            ),
            (
                "insert into q values (9007199254740992, 0.1, 9007199254740992, 0.5), (1, 1, 1, 1), (2, 2.5, 2.5, 2.5)",
                "",
            ),
            (
                "select (select count(*) from q where q.f = o.b), (select count(*) from q where q.b = o.f), (select count(*) from q where q.f = o.n), (select count(*) from q where q.n = o.f), (select count(*) from q where q.f = o.r), (select count(*) from q where q.r = o.f) from o order by o.b",
                "1|1|1|1|1|1\n0|0|1|1|1|1\n1|0|0|1|0|0",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.f = o.b) or o.b = 0",
                "2",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.n = o.f) or o.b = 0",
                "3",
            ),
            (
                "select o.b, exists (select 1 from q where q.f = o.b), not exists (select 1 from q where q.b = o.f), exists (select 1 from q where q.n = o.n and q.f = o.b) from o order by o.b",
                "1|t|f|t\n3|f|t|f\n9007199254740993|t|t|f",
            ),
            (
                "select count(*) from o where not exists (select 1 from q where q.f = o.n) or o.b = 0",
                "1",
            ),
            (
                "select count(*) from o where exists (select 1 from q where q.r = o.f and q.b = o.b) or o.b = 0",
                "1",
            ),
        ],
    );
}
