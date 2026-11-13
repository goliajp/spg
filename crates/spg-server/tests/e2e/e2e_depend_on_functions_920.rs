//! `pg_depend` records what depends on a user function and on a trigger's
//! table, as PostgreSQL 18.6 does: a column default and a table's or a
//! domain's CHECK on each function it calls, a trigger on its function and
//! its table. pg_dump orders a dump by these rows, and without them put a
//! domain ahead of the function its CHECK calls, so the dump did not
//! restore. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn what_calls_a_function_depends_on_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        r#"create schema s"#,
        r#"create function s.pos(int) returns boolean language sql immutable as 'select $1 > 0'"#,
        r#"create domain posint as int check (s.pos(value))"#,
        r#"create table g (x int default s.pos(1)::int check (s.pos(x)))"#,
        r#"create function lg() returns trigger language plpgsql as $$ begin return new; end $$"#,
        r#"create trigger tg after insert on g for each row execute function lg()"#,
    ] {
        ok(&mut s, sql);
    }
    let rows = q(&mut s, r#"select classid::regclass, case classid when 'pg_constraint'::regclass then (select conname::text from pg_constraint where oid = objid) when 'pg_trigger'::regclass then (select tgname::text from pg_trigger where oid = objid) when 'pg_attrdef'::regclass then 'attrdef' when 'pg_type'::regclass then objid::regtype::text else objid::text end, objsubid, refclassid::regclass, case refclassid when 'pg_proc'::regclass then refobjid::regproc::text when 'pg_class'::regclass then refobjid::regclass::text when 'pg_type'::regclass then refobjid::regtype::text else refobjid::text end, refobjsubid, deptype from pg_depend where (refclassid = 'pg_proc'::regclass and refobjid in (select oid from pg_proc where proname in ('pos','lg'))) or classid = 'pg_trigger'::regclass order by 1, 2, 4, 5"#).unwrap();
    assert_eq!(
        rows,
        [
            "pg_attrdef|attrdef|0|pg_proc|s.pos|0|n",
            "pg_constraint|g_x_check|0|pg_proc|s.pos|0|n",
            "pg_constraint|posint_check|0|pg_proc|s.pos|0|n",
            "pg_trigger|tg|0|pg_proc|lg|0|n",
            "pg_trigger|tg|0|pg_class|g|0|a",
        ]
    );
}

/// A foreign key's internal triggers depend on its constraint alone.
#[test]
fn a_foreign_keys_triggers_depend_on_its_constraint() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table p (id int primary key)");
    ok(&mut s, "create table c (pid int references p)");
    let rows = q(
        &mut s,
        "select d.refclassid::regclass, c.conname::text, d.deptype, count(*) \
         from pg_depend d join pg_constraint c on c.oid = d.refobjid \
         where d.classid = 'pg_trigger'::regclass group by 1, 2, 3 order by 1, 2, 3",
    )
    .unwrap();
    assert_eq!(rows, ["pg_constraint|c_pid_fkey|i|4"]);
}
