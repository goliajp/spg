//! `name[]` is a type of its own, as on PostgreSQL 18.6: a column of it,
//! a cast to it, an ARRAY of names and `array_agg` over a name all answer
//! `name[]` and cut an element to 63 bytes, and `pg_policies.roles` is one.
//! An array kept as element text (`cidr[]`, `macaddr[]`, `bit[]`, `name[]`)
//! takes an element or another of its kind with `||`, where SPG joined the
//! two as text. Expected values are PostgreSQL 18.6's.

use crate::e2e_array_type_oids_v7400::column_type_oids;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn name_arrays_are_their_own_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table na (x name[], y name)",
        "insert into na values ('{p,q}', 'r'), (array['s'::name], 't')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select pg_typeof('{a,b}'::name[]), pg_typeof(array['a'::name, 'b'::text])",
            vec!["name[]|name[]"],
        ),
        (
            "select x, pg_typeof(x), x[1], pg_typeof(x[1]), 'p' = any(x) from na order by y",
            vec!["{p,q}|name[]|p|name|t", "{s}|name[]|s|name|f"],
        ),
        (
            "select pg_typeof(array_agg(y)), array_agg(y order by y) from na",
            vec!["name[]|{r,t}"],
        ),
        (
            "select x || 'z'::name, pg_typeof(x || 'z'::name) from na order by y",
            vec!["{p,q,z}|name[]", "{s,z}|name[]"],
        ),
        (
            "select length(('{' || repeat('a', 70) || '}')::name[]::text) - 2",
            vec!["63"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        column_type_oids(&mut s, "select x, array[y] from na"),
        vec![1003, 1003]
    );
    assert_eq!(
        column_type_oids(&mut s, "select array_agg(y) from na"),
        vec![1003]
    );
    // typed without a value to read it from, as a view's subquery column is
    ok(
        &mut s,
        "create view nv as select array[(select y from na limit 1)] as c from na",
    );
    assert_eq!(
        ok(
            &mut s,
            "select format_type(atttypid, atttypmod) from pg_attribute \
             where attrelid = 'nv'::regclass and attnum > 0"
        ),
        ["name[]"]
    );
}

#[test]
fn element_text_arrays_concatenate() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        (
            "select '{1.2.3.0/24}'::cidr[] || '{1.2.4.0/24}'::cidr[], \
             '1.2.4.0/24'::cidr || '{1.2.3.0/24}'::cidr[], '{1.2.3.0/24}'::cidr[] || null::cidr",
            "{1.2.3.0/24,1.2.4.0/24}|{1.2.4.0/24,1.2.3.0/24}|{1.2.3.0/24,NULL}",
        ),
        (
            "select '{08:00:2b:01:02:03}'::macaddr[] || '08:00:2b:01:02:04'::macaddr, \
             pg_typeof('{08:00:2b:01:02:03}'::macaddr[] || '08:00:2b:01:02:04'::macaddr)",
            "{08:00:2b:01:02:03,08:00:2b:01:02:04}|macaddr[]",
        ),
        (
            "select '{101}'::bit(3)[] || B'110', pg_typeof('{101}'::bit(3)[] || B'110')",
            "{101,110}|bit[]",
        ),
        (
            "select array_append('{1.2.3.0/24}'::cidr[], '1.2.4.0/24'::cidr), \
             array_prepend('a'::name, '{b}'::name[])",
            "{1.2.3.0/24,1.2.4.0/24}|{a,b}",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}

#[test]
fn policy_roles_are_names() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table pt (a int)",
        "create role \"r x\"",
        "create role r2",
        "create policy p1 on pt using (a > 0)",
        "create policy p2 on pt to \"r x\", r2 using (a > 1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select policyname, roles, pg_typeof(roles), 'r2' = any(roles) from pg_policies \
             where tablename = 'pt' order by 1"
        ),
        ["p1|{public}|name[]|f", "p2|{\"r x\",r2}|name[]|t"]
    );
}
