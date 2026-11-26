//! 9.2.0 — the order a statement's triggers raise their notices in, and
//! what each sees of the table it writes, as PostgreSQL 18.6 reports them:
//! the BEFORE statement trigger, each row's BEFORE trigger seeing the rows
//! before it, then once the rows are written each row's AFTER trigger
//! seeing them all, and the AFTER statement trigger.

use crate::e2e_copy_903::{ok, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn triggers_raise_in_postgres_order_and_see_what_it_sees() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table tn (id int, v int)",
        "insert into tn values (1, 1), (2, 2), (3, 3)",
        "create function tn_r() returns trigger language plpgsql as $$ begin raise notice '% % % %', \
         tg_when, tg_op, coalesce(new.id, old.id), (select sum(v) from tn); return coalesce(new, old); end $$",
        "create function tn_s() returns trigger language plpgsql as $$ begin raise notice \
         '% stmt % %', tg_when, tg_op, (select sum(v) from tn); return null; end $$",
        "create trigger r1 before update or delete or insert on tn for each row execute function tn_r()",
        "create trigger r2 after update or delete or insert on tn for each row execute function tn_r()",
        "create trigger s1 before update or delete or insert on tn for each statement execute function tn_s()",
        "create trigger s2 after update or delete or insert on tn for each statement execute function tn_s()",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "update tn set v = v * 10 where id < 3",
            [
                "BEFORE stmt UPDATE 6",
                "BEFORE UPDATE 1 6",
                "BEFORE UPDATE 2 15",
                "AFTER UPDATE 1 33",
                "AFTER UPDATE 2 33",
                "AFTER stmt UPDATE 33",
            ],
        ),
        (
            "delete from tn where id > 1",
            [
                "BEFORE stmt DELETE 33",
                "BEFORE DELETE 3 33",
                "BEFORE DELETE 2 30",
                "AFTER DELETE 3 10",
                "AFTER DELETE 2 10",
                "AFTER stmt DELETE 10",
            ],
        ),
        (
            "insert into tn values (4, 4), (5, 5)",
            [
                "BEFORE stmt INSERT 10",
                "BEFORE INSERT 4 10",
                "BEFORE INSERT 5 14",
                "AFTER INSERT 4 19",
                "AFTER INSERT 5 19",
                "AFTER stmt INSERT 19",
            ],
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert_eq!(r.error, None, "{sql}");
        assert_eq!(r.notices, want, "{sql}");
    }
    let _ = child.kill();
}
