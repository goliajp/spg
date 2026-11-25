//! 9.2.0 — the types arrays of char(n) and of `"char"` are named, and the
//! type an untyped literal takes beside a typed sibling (in ARRAY, COALESCE,
//! VALUES and UNION): the sibling's without its length or precision, so
//! `'bb'` beside a char(3) is not padded and `'2.25'` beside a numeric(3,1)
//! is not rounded. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_array_of_char_is_named_as_on_pg() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select pg_typeof(null::char(2)[]), pg_typeof(array['a'::char(2)]), pg_typeof('{a}'::char(2)[])",
                "character[]|character[]|character[]",
            ),
            (
                "select pg_typeof(a) from (select null::char(3)[] as a) s",
                "character[]",
            ),
            (
                "select pg_typeof(a) from (select '{x}'::char(3)[] as a) s",
                "character[]",
            ),
            (
                "select '{a}'::\"char\"[], pg_typeof('{a}'::\"char\"[])",
                "{a}|\"char\"[]",
            ),
            (
                "select pg_typeof(null::varchar(2)[]), pg_typeof(array['a'::varchar(2)]), pg_typeof(array['a'::char])",
                "character varying[]|character varying[]|character[]",
            ),
            (
                "select pg_typeof('a'::\"char\"), 'ab'::\"char\"",
                "\"char\"|a",
            ),
            ("create table ct (a char(2)[], b \"char\")", ""),
            ("insert into ct values ('{a}', 'q')", ""),
            (
                "select pg_typeof(a), pg_typeof(b), a, b from ct",
                "character[]|\"char\"|{\"a \"}|q",
            ),
            (
                "select format_type(atttypid, atttypmod) from pg_attribute where attrelid = 'ct'::regclass and attnum > 0 order by attnum",
                "character(2)[]\n\"char\"",
            ),
            ("create table c2 (a \"char\"[], b char(2)[])", ""),
            (
                "insert into c2 values ('{ab,c}', '{x,yz}'), (array['q'::\"char\"], array['w'::char(2)])",
                "",
            ),
            (
                "select a, b, pg_typeof(a), pg_typeof(b) from c2 order by a",
                "{a,c}|{\"x \",yz}|\"char\"[]|character[]\n{q}|{\"w \"}|\"char\"[]|character[]",
            ),
            (
                "select format_type(atttypid, atttypmod), attndims from pg_attribute where attrelid = 'c2'::regclass and attnum > 0 order by attnum",
                "\"char\"[]|1\ncharacter(2)[]|1",
            ),
            (
                "select 'a'::\"char\" = any(a), a[1], array_length(a, 1) from c2 order by 2",
                "t|a|2\nf|q|1",
            ),
            (
                "select array_agg(x) from (values ('a'::\"char\"), ('b'::\"char\")) v(x)",
                "{a,b}",
            ),
            (
                "select pg_typeof(array_agg(x)) from (values ('a'::\"char\")) v(x)",
                "\"char\"[]",
            ),
            (
                "select '{a}'::\"char\"[] = '{a}'::\"char\"[], '{ab}'::\"char\"[]",
                "t|{a}",
            ),
            (
                "select pg_typeof(array['a'::char]), array['a'::char(3), 'bb']",
                "character[]|{\"a  \",bb}",
            ),
        ],
    );
}

#[test]
fn an_untyped_literal_takes_its_siblings_type_without_a_modifier() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select array['a'::char(3), 'bb'], array['ab'::varchar(2), 'xyz'], array[1.5::numeric(3,1), '2.25'], array['10:00:00.5'::time(0), '11:00:00.25']",
                "{\"a  \",bb}|{ab,xyz}|{1.5,2.25}|{10:00:01,11:00:00.25}",
            ),
            (
                "select coalesce(null::char(3), 'bb') || '|', coalesce(null::numeric(3,1), '2.25')",
                "bb||2.25",
            ),
            (
                "select x from (values ('a'::char(3)), ('bb')) v(x)",
                "a  \nbb",
            ),
            (
                "select coalesce(null::interval hour to minute, '1 day 2 hours 3 min 4 sec'), coalesce(null::varchar(2), 'xyz'), coalesce(null::timestamp(0), '2020-01-01 10:00:00.7'), coalesce(null::char(3), 'bb')||'|', coalesce(null::bit(3), '10101')",
                "1 day 02:03:04|xyz|2020-01-01 10:00:00.7|bb||10101",
            ),
            (
                "select coalesce(null::numeric(3,1), 2.25), coalesce(1.25::numeric(3,1), '2.25')",
                "2.25|1.3",
            ),
            (
                "select x || '|' from (values ('a'::char(3)), ('bb')) v(x)",
                "a|\nbb|",
            ),
            (
                "select x || '|' from (select 'a'::char(3) as x union all select 'bb') s",
                "a|\nbb|",
            ),
            (
                "select x || '|' from (values ('ab'::varchar(2)), ('xyz')) v(x)",
                "ab|\nxyz|",
            ),
            (
                "select x from (values (1.5::numeric(3,1)), ('2.25')) v(x)",
                "1.5\n2.25",
            ),
            (
                "select x || '|' from (values ('bb'), ('a'::char(3))) v(x)",
                "bb|\na|",
            ),
            (
                "select coalesce(null::numeric(3,1), 2.25::numeric), coalesce(null::numeric(3,1), 2.25), coalesce(null::varchar(2), 'xyz'::varchar(5))",
                "2.25|2.25|xyz",
            ),
            (
                "select x from (values ('2.25'), (1.5::numeric(3,1))) v(x)",
                "2.25\n1.5",
            ),
            (
                "select x from (values ('xyz'), ('ab'::varchar(2))) v(x)",
                "xyz\nab",
            ),
            (
                "create table vt as select x from (values ('ab'::varchar(2)), ('xyz')) v(x)",
                "",
            ),
            (
                "create table vh as select x from (values ('xyz'), ('ab'::varchar(2))) v(x)",
                "",
            ),
            (
                "select attrelid::regclass, format_type(atttypid, atttypmod) from pg_attribute where attrelid in ('vt'::regclass, 'vh'::regclass) and attnum > 0 order by 1",
                "vt|character varying\nvh|character varying",
            ),
        ],
    );
}

#[test]
fn a_char_array_column_reads_back_after_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create table cr (a \"char\"[], b char(2)[])",
        "insert into cr values ('{ab,c}', '{x,yz}')",
        "checkpoint",
    ] {
        ok(&mut s, sql);
    }
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select a, b, pg_typeof(a), pg_typeof(b) from cr",
                "{a,c}|{\"x \",yz}|\"char\"[]|character[]",
            ),
            (
                "select format_type(atttypid, atttypmod) from pg_attribute where attrelid = 'cr'::regclass and attnum > 0 order by attnum",
                "\"char\"[]\ncharacter(2)[]",
            ),
        ],
    );
}
