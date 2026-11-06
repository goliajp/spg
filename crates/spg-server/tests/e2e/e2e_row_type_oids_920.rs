//! 9.2.0 — a table's or view's row type has an oid of its own, as in
//! PostgreSQL 18.6: `pg_class.reltype` is not the relation's oid, the
//! `pg_type` row's `typrelid` points back, and the relation's oid names no
//! type, so `format_type` of it is `???` (SPG answered the table's name).
//! The row type has an array type, `_t`, numbered with it (relation, array,
//! row type): a column declared `t[]` was `text[]`, and pg_dump wrote it
//! back as that. The numbers hold across a crash and a checkpoint.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_row_type_has_an_oid_of_its_own() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create table ra (x int)",
        "create table rw (r ra)",
        "create view rv as select 1 a",
        "create function rf() returns ra language sql as 'select null::ra'",
    ] {
        ok(&mut s, sql);
    }
    let reltypes = one(
        &mut s,
        "select string_agg(reltype::text, ' ' order by relname) from pg_class \
         where relname in ('ra', 'rv', 'rw')",
    );
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "select format_type('ra'::regclass::oid, null), format_type(reltype, null), \
                 reltype <> oid, (select typrelid from pg_type where oid = c.reltype) = oid, \
                 'ra'::regtype::oid = reltype from pg_class c where relname = 'ra'"
            ),
            ["???|ra|t|t|t"]
        );
        assert_eq!(
            ok(
                s,
                "select format_type(atttypid, atttypmod), \
                 atttypid = (select reltype from pg_class where relname = 'ra') \
                 from pg_attribute where attrelid = 'rw'::regclass and attname = 'r'"
            ),
            ["ra|t"]
        );
        assert_eq!(
            ok(
                s,
                "select prorettype = (select reltype from pg_class where relname = 'ra') \
                 from pg_proc where proname = 'rf'"
            ),
            ["t"]
        );
        assert_eq!(
            ok(
                s,
                "select format_type(reltype, null), reltype <> oid, format_type(oid, null) \
                 from pg_class where relname = 'rv'"
            ),
            ["rv|t|???"]
        );
        assert_eq!(
            ok(
                s,
                "select count(*) from pg_class c join pg_type t on t.oid = c.oid \
                 where c.relname in ('ra', 'rw', 'rv')"
            ),
            ["0"]
        );
        assert_eq!(
            ok(
                s,
                "select typname || ' ' || typtype::text from pg_type t join pg_class c \
                 on c.reltype = t.oid where c.relname in ('ra', 'rv') order by 1"
            ),
            ["ra c", "rv c"]
        );
        assert_eq!(
            ok(
                s,
                "select count(*) from (select oid from pg_type group by oid having count(*) > 1) d"
            ),
            ["0"]
        );
        assert_eq!(
            one(
                s,
                "select string_agg(reltype::text, ' ' order by relname) from pg_class \
                 where relname in ('ra', 'rv', 'rw')"
            ),
            reltypes
        );
    });
    let mut s = reconnect(&dir);
    let before = one(&mut s, "select reltype from pg_class where relname = 'ra'");
    ok(&mut s, "alter table ra rename to rz");
    assert_eq!(
        ok(
            &mut s,
            "select format_type(reltype, null) || ' ' || ('rz'::regtype::oid = reltype) \
             || ' ' || (reltype = $1) from pg_class where relname = 'rz'"
                .replace("$1", &before)
                .as_str()
        ),
        ["rz true true"]
    );
    let view = one(&mut s, "select reltype from pg_class where relname = 'rv'");
    ok(&mut s, "alter view rv rename to ru");
    assert_eq!(
        one(&mut s, "select reltype from pg_class where relname = 'ru'"),
        view
    );
    ok(&mut s, "drop function rf()");
    ok(&mut s, "drop table rw");
    ok(&mut s, "drop table rz");
    ok(&mut s, "drop view ru");
    assert_eq!(
        ok(
            &mut s,
            &format!("select count(*) from pg_type where oid in ({before}, {view})")
        ),
        ["0"]
    );
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_function_takes_and_returns_a_qualified_row_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create schema app",
        "create table app.t (id int, a text)",
        "create view app.v as select id, a from app.t",
        "create table pt (k int)",
        "create function app.g() returns app.t language sql as 'select null::app.t'",
        "create function app.h(x app.v) returns setof app.v language sql as 'select x'",
        "create function f2(x pt) returns pt language sql as 'select x'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, refused) in [
        (
            "create function f3(x app.pt) returns int language sql as 'select 1'",
            "type app.pt does not exist",
        ),
        (
            "create function f4() returns app.pt language sql as 'select 1'",
            "type \"app.pt\" does not exist",
        ),
        (
            "create function f5(x t) returns int language sql as 'select 1'",
            "type t does not exist",
        ),
    ] {
        let e = crate::e2e_drop_column_920::err(&mut s, sql);
        assert!(e.contains(refused), "{sql}: {e}");
    }
    // each type used that is not built in is a dependency, which is what
    // makes pg_dump write a table ahead of a function using its row type
    for sql in [
        "create type app.e as enum ('a')",
        "create table app.z (a app.e, n int, b app.e[], d app.t)",
        "create function app.fe(x app.e[], y app.e, out o app.t) language sql \
         as 'select null::app.t'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select p.proname || ' ' || d.refobjid::regtype from pg_depend d \
             join pg_proc p on p.oid = d.objid where d.classid = 'pg_proc'::regclass \
             and d.refclassid = 'pg_type'::regclass and d.deptype = 'n' order by 1"
        ),
        [
            "f2 pt",
            "fe app.e",
            "fe app.e[]",
            "fe app.t",
            "g app.t",
            "h app.v"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select d.objsubid || ' ' || d.refobjid::regtype from pg_depend d \
             where d.classid = 'pg_class'::regclass and d.objid = 'app.z'::regclass \
             and d.refclassid = 'pg_type'::regclass order by 1"
        ),
        ["1 app.e", "3 app.e[]", "4 app.t"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select count(*) from pg_depend d join pg_class c on c.reltype = d.objid \
             where d.classid = 'pg_type'::regclass and d.refclassid = 'pg_class'::regclass \
             and d.refobjid = c.oid and d.deptype = 'i' and c.relname in ('t', 'v', 'z')"
        ),
        ["3"]
    );
    ok(&mut s, "set search_path = app, public");
    ok(
        &mut s,
        "create function f6(x t) returns setof v language sql as 'select null::v'",
    );
    assert_eq!(
        ok(
            &mut s,
            "select proname || ' ' || prorettype::regtype || ' ' || array_to_string(proargtypes::regtype[], ',') \
             from pg_proc where proname in ('g', 'h', 'f2', 'f6') order by 1"
        ),
        ["f2 pt pt", "f6 v t", "g t ", "h v v"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_relation_has_an_array_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create table at1 (a int, b text)",
        "create table at2 (x at1[])",
        "insert into at2 values (array[row(1,'x')::at1, row(2,'y')::at1])",
        "create function fa(x at1[]) returns int language sql as 'select 1'",
        "create view av1 as select 1 a",
        "create schema app",
        "create table app.t (i int)",
        "create type pr as (a int, b text)",
        "create type md as enum ('x', 'y')",
        "create table ct (p pr[], m md[])",
        "insert into ct values (array[row(1,'q')::pr], array['x'::md])",
        "create function fq(y app.t[]) returns app.t[] language sql as 'select y'",
    ] {
        ok(&mut s, sql);
    }
    // an element of an array of a user type is of that type
    assert_eq!(
        ok(
            &mut s,
            "select pg_typeof(p[1])::text || ' ' || pg_typeof(m[1])::text || ' ' \
             || pg_typeof(p)::text from ct"
        ),
        ["pr md pr[]"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_get_function_arguments('fq'::regproc) || ' / ' \
             || pg_get_function_result('fq'::regproc)"
        ),
        ["y app.t[] / app.t[]"]
    );
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "select (t.oid::int8 - c.oid::int8)::text || ' ' || (c.reltype::int8 - c.oid::int8) \
                 || ' ' || t.typname || ' ' || t.typcategory::text || ' ' || (t.typelem = c.reltype) \
                 || ' ' || ((select typarray from pg_type where oid = c.reltype) = t.oid) || ' ' \
                 || format_type(t.oid, null) || ' ' || t.typalign::text from pg_class c \
                 join pg_type t on t.typelem = c.reltype where c.relname = 'at1'"
            ),
            ["1 2 _at1 A true true at1[] d"]
        );
        assert_eq!(
            ok(
                s,
                "select '_at1'::regtype::text || ' ' || 'at1[]'::regtype::text || ' ' \
                 || ('_at1'::regtype = (select typarray from pg_type where typname = 'at1'))"
            ),
            ["at1[] at1[] true"]
        );
        assert_eq!(
            ok(
                s,
                "select x::text || ' ' || x[1].b || ' ' || pg_typeof(x) || ' ' || pg_typeof(x[1]) \
                 from at2"
            ),
            [r#"{"(1,x)","(2,y)"} x at1[] at1"#]
        );
        assert_eq!(
            ok(
                s,
                "select format_type(atttypid, atttypmod) || ' ' || (atttypid = '_at1'::regtype) \
                 from pg_attribute where attrelid = 'at2'::regclass and attname = 'x'"
            ),
            ["at1[] true"]
        );
        assert_eq!(
            ok(
                s,
                "select proargtypes::text = '_at1'::regtype::oid::text from pg_proc \
                 where proname = 'fa'"
            ),
            ["t"]
        );
        assert_eq!(
            ok(
                s,
                "select deptype from pg_depend where objid = '_at1'::regtype \
                 and refobjid = 'at1'::regtype"
            ),
            ["i"]
        );
        assert_eq!(
            ok(
                s,
                "select format_type(typarray, null) from pg_type where typname = 'av1'"
            ),
            ["av1[]"]
        );
        assert_eq!(
            ok(
                s,
                "select 'app._t'::regtype::text || ' ' || 'app.t[]'::regtype::text"
            ),
            ["app.t[] app.t[]"]
        );
        assert_eq!(
            ok(
                s,
                "select count(*) from pg_type group by oid having count(*) > 1"
            ),
            Vec::<String>::new()
        );
    });
    let mut s = reconnect(&dir);
    let arr = one(&mut s, "select '_at1'::regtype::oid");
    ok(&mut s, "alter table at1 rename to at9");
    assert_eq!(
        ok(
            &mut s,
            "select string_agg(typname, ' ' order by typname) from pg_type \
             where typname like '%at9' or typname like '%at1'"
        ),
        ["_at9 at9"]
    );
    assert_eq!(one(&mut s, "select '_at9'::regtype::oid"), arr);
    // a signature naming the relation's types names them by the new name
    for sql in [
        "create table rn1 (a int)",
        "create function frn(x rn1, y rn1[]) returns rn1 language sql as 'select x'",
        "alter table rn1 rename to rn2",
        "create view rv1 as select 1 a",
        "create function frv(x rv1) returns int language sql as 'select 1'",
        "alter view rv1 rename to rv2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select pg_get_function_arguments('frn'::regproc) || ' / ' \
             || pg_get_function_result('frn'::regproc) || ' / ' \
             || pg_get_function_arguments('frv'::regproc)"
        ),
        ["x rn2, y rn2[] / rn2 / x rv2"]
    );
    ok(&mut s, "drop function frn(rn2, rn2[])");
    ok(&mut s, "drop function frv(rv2)");
    ok(&mut s, "drop function fa(at9[])");
    ok(&mut s, "drop table at2");
    ok(&mut s, "drop table at9");
    assert_eq!(
        ok(
            &mut s,
            &format!("select count(*) from pg_type where oid = {arr} or typname = 'at9'")
        ),
        ["0"]
    );
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A transaction that writes to a table another session made after it began
/// takes the table with its row type and array type, and its commit keeps
/// them.
#[test]
fn a_transaction_takes_a_new_table_with_its_types() {
    const TYPES: &str = "select format_type(reltype, null) || ' ' \
        || format_type((select typarray from pg_type where oid = reltype), null) || ' ' \
        || ('_adt'::regtype = (select typarray from pg_type where oid = reltype)) \
        from pg_class where relname = 'adt'";
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    let mut b = reconnect(&dir);
    ok(&mut a, "begin");
    // a transaction works on a copy of the database from its first DDL
    ok(&mut a, "create table own (x int)");
    ok(&mut b, "create table adt (a int)");
    let seen = one(&mut b, TYPES);
    assert_eq!(seen, "adt adt[] true");
    ok(&mut a, "insert into adt values (1)");
    assert_eq!(one(&mut a, TYPES), seen);
    ok(&mut a, "commit");
    assert_eq!(one(&mut b, TYPES), seen);
    let mut c = reconnect(&dir);
    assert_eq!(one(&mut c, TYPES), seen);
    child.kill().unwrap();
    child.wait().unwrap();
}
