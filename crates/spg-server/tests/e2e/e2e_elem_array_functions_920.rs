//! The array functions and operators over an array kept as element text
//! (`cidr[]`, `macaddr[]`, `bit[]`, `name[]`) answer as on `text[]` of its
//! elements, each value first read as an element (`08-00-2b-01-02-03`
//! finds `08:00:2b:01:02:03`), and an array they answer is of the same
//! type. `array_cat` refused two of one type, `array_remove` and
//! `array_replace` any element, a slice the array, `@>` / `&&` read it as
//! JSON and `array_reverse` / `array_sort` / `trim_array` / `array_shuffle`
//! did not exist for it. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn array_functions_take_arrays_kept_as_element_text() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table ca (c cidr[])",
        "insert into ca values ('{1.2.3.0/24,1.2.4.0/24}')",
        "create table mb (m macaddr[], b bit(3)[], n name[], y name)",
        "insert into mb values ('{08:00:2b:01:02:03,08:00:2b:01:02:04}', '{101,110}', \
         '{p,q}', 'r')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select array_cat(c, c) from ca",
            "{1.2.3.0/24,1.2.4.0/24,1.2.3.0/24,1.2.4.0/24}",
        ),
        (
            "select array_remove(c, '1.2.3.0/24') from ca",
            "{1.2.4.0/24}",
        ),
        (
            "select array_replace(c, '1.2.3.0/24', '9.9.9.0/24') from ca",
            "{9.9.9.0/24,1.2.4.0/24}",
        ),
        (
            "select c[2], c[1:1], pg_typeof(c[1:1]) from ca",
            "1.2.4.0/24|{1.2.3.0/24}|cidr[]",
        ),
        (
            "select array_reverse(c), array_sort(c) from ca",
            "{1.2.4.0/24,1.2.3.0/24}|{1.2.3.0/24,1.2.4.0/24}",
        ),
        (
            "select '1.2.3.0/24' = any(c), c @> '{1.2.3.0/24}', c && '{9.9.9.0/24}' from ca",
            "t|t|f",
        ),
        (
            "select trim_array(c, 1), array_shuffle(c) is not null from ca",
            "{1.2.3.0/24}|t",
        ),
        (
            "select pg_typeof(array_cat(c, c)), pg_typeof(array_reverse(c)) from ca",
            "cidr[]|cidr[]",
        ),
        (
            "select array_remove(m, '08-00-2b-01-02-03'), array_replace(b, B'101', B'111'), \
             array_remove(n, 'p'), array_cat(n, '{z}') from mb",
            "{08:00:2b:01:02:04}|{111,110}|{q}|{p,q,z}",
        ),
        (
            "select m[2:2], n[2:2], pg_typeof(n[2:2]), array_reverse(n), array_sort(b) from mb",
            "{08:00:2b:01:02:04}|{q}|name[]|{q,p}|{101,110}",
        ),
        (
            "select m @> '{08:00:2b:01:02:04}', b && '{111}', n <@ '{p,q,r}', '{p}' <@ n from mb",
            "t|f|t|t",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // typed where no value says it, as a view's columns are
    ok(
        &mut s,
        "create view mv as select array_cat(n, n) as a, array_remove(n, 'p') as b, \
         array(select y from mb) as c, array_replace(n, 'p', 'z') as d, n[1:1] as e from mb",
    );
    assert_eq!(
        ok(
            &mut s,
            "select string_agg(attname || ' ' || format_type(atttypid, atttypmod), ', ' \
             order by attnum) from pg_attribute where attrelid = 'mv'::regclass and attnum > 0"
        ),
        ["a name[], b name[], c name[], d name[], e name[]"]
    );
}
