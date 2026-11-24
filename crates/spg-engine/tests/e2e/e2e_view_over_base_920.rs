//! 9.2.0 — a statement that writes through an updatable view reaches its
//! base by the view's columns alone: one listing its base's columns in
//! another order wrote a positional INSERT into the wrong ones, and a
//! column the view leaves out could be read and written through it.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_reordered_view_takes_its_own_order() {
    let mut e = Engine::new();
    let cases = [
        ("create table j (id int primary key, st int, n int)", ""),
        ("create view jo as select st, id from j", ""),
        ("insert into jo values (5, 6)", ""),
        ("select * from j", "6|5|"),
        ("insert into jo values (7, 8) returning *", "7|8"),
        ("insert into jo values (9, 10) returning jo", "(9,10)"),
        (
            "insert into jo (id) values (1) returning jo.*, jo.st, id",
            "|1||1",
        ),
        (
            "update jo set n = 3",
            "ERROR:  42703: column \"n\" of relation \"jo\" does not exist",
        ),
        (
            "update jo set st = 1 where n = 3",
            "ERROR:  42703: column \"n\" does not exist",
        ),
        (
            "update jo set st = 1 where id = 8 returning n",
            "ERROR:  42703: column \"n\" does not exist",
        ),
        (
            "delete from jo where n is null",
            "ERROR:  42703: column \"n\" does not exist",
        ),
        (
            "insert into jo (n) values (1)",
            "ERROR:  42703: column \"n\" of relation \"jo\" does not exist",
        ),
        (
            "insert into jo (st, id) values (1, 8) on conflict (id) do update set st = jo.st + excluded.st returning *, old.st, new.*",
            "8|8|7|8|8",
        ),
        ("select * from jo where id = 8 order by 1", "8|8"),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_view_joins_by_its_own_names() {
    let mut e = Engine::new();
    let cases = [
        ("create table j (id int primary key, st text, n int)", ""),
        ("insert into j values (1,'q',10),(2,'q',20),(3,'d',30)", ""),
        ("create view jv as select id, st from j", ""),
        (
            "create view jr as select n as num, id as key, st as label, n * 2 as dbl from j where n < 100",
            "",
        ),
        (
            "create table q (i int, z int, key int, num int, label text)",
            "",
        ),
        ("insert into q values (2, 7, 22, 222, 'lab')", ""),
        ("update jv set st = 'a' where id = 2 returning *", "2|a"),
        (
            "update jv set st = 'a' where id = 2 returning jv.*, st",
            "2|a|a",
        ),
        ("update jv set st = 'a' where id = 2 returning jv", "(2,a)"),
        (
            "update jv set st = 'b' from q where id = i returning jv.*, z",
            "2|b|7",
        ),
        (
            "update jv set st = 'b' from q where jv.id = q.i returning *",
            "2|b|2|7|22|222|lab",
        ),
        (
            "update jv v set st = 'c' from q where v.id = q.i returning v.st, z",
            "c|7",
        ),
        (
            "delete from jv using q where id = i and z = 8 returning *",
            "",
        ),
        (
            "update jr set label = 'x' where key = 2 returning *",
            "20|2|x|40",
        ),
        (
            "update jr set label = jr.label || q.label from q where jr.key = q.i returning jr.*, q.label",
            "20|2|xlab|40|lab",
        ),
        (
            "update jr r set num = q.num / 10 from q where r.key = q.i returning *",
            "22|2|xlab|44|2|7|22|222|lab",
        ),
        (
            "update jr set num = z from q where dbl = 44 and i = 2 returning dbl, q.num, jr.num, z",
            "14|222|7|7",
        ),
        (
            "update jr set num = num + 1 from q where i = 2 and dbl = 14 and jr.key = 2",
            "ERROR:  42702: column reference \"num\" is ambiguous",
        ),
        (
            "delete from jr using q where jr.key = q.i returning jr.key, q.key, dbl",
            "2|22|14",
        ),
        (
            "delete from jr using q where dbl = 2 * 10 and q.num = 222 returning jr.*, q.i",
            "10|1|q|20|2",
        ),
        ("select * from j order by 1", "3|d|30"),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn nested_and_computed_views_and_merge() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table b (id int primary key, st text, n int default 5, hid text default 'h')",
            "",
        ),
        ("create table k (x int, lim int)", ""),
        ("insert into k values (1, 1), (2, 2), (3, 100)", ""),
        ("insert into b values (1,'a',1), (2,'b',2), (3,'c',3)", ""),
        (
            "create view v1 as select n, id, st from b t where exists (select 1 from k where k.x = t.id and t.n < lim + 5)",
            "",
        ),
        (
            "create view v2 (key, label) as select id, st from v1 where n < 50",
            "",
        ),
        (
            "create view v3 as select label, key from v2 w where w.key > 0 with cascaded check option",
            "",
        ),
        ("create view v4 as select id, st || '!' as ex, n from b", ""),
        ("create view v5 as select * from v4", ""),
        (
            "create view v6 as select ex as e2, id from v5 where n > 0",
            "",
        ),
        (
            "insert into v3 values ('z', 4)",
            "ERROR:  44000: new row violates check option for view \"v1\"\nDETAIL:  Failing row contains (4, z, 5, h).",
        ),
        (
            "update v3 set label = label || '1' where key = 1 returning *",
            "a1|1",
        ),
        (
            "update v3 q set label = q.label || '2' where q.key = 2 returning q.*, q",
            "b2|2|(b2,2)",
        ),
        (
            "update v3 set key = -1 where key = 3",
            "ERROR:  44000: new row violates check option for view \"v1\"\nDETAIL:  Failing row contains (-1, c, 3, h).",
        ),
        (
            "update v2 set n = 3",
            "ERROR:  42703: column \"n\" of relation \"v2\" does not exist",
        ),
        (
            "update v2 set label = 'x' where n = 3",
            "ERROR:  42703: column \"n\" does not exist",
        ),
        (
            "update v2 set label = 'x' where v2.n = 3",
            "ERROR:  42703: column v2.n does not exist",
        ),
        (
            "update v2 set label = 'x' where id = 1",
            "ERROR:  42703: column \"id\" does not exist",
        ),
        (
            "update v2 set label = 'x' where exists (select 1 from k where k.x = key and n = 1)",
            "ERROR:  42703: column \"n\" does not exist",
        ),
        (
            "update v2 set label = 'x' where key = 1 returning hid",
            "ERROR:  42703: column \"hid\" does not exist",
        ),
        (
            "update v2 set label = 'x' where key = 1 returning ctid",
            "ERROR:  42703: column \"ctid\" does not exist",
        ),
        (
            "update v2 set label = (select min(lim)::text from k where x = key) where key in (select x from k where x < 3) returning *",
            "1|1\n2|2",
        ),
        (
            "update v2 set label = u.a from unnest(array[1], array['uu']) u(i, a) where key = i returning *, u.a",
            "1|uu|1|uu|uu",
        ),
        (
            "delete from v2 using k where key = x and k.lim = 2 returning label, lim",
            "2|2",
        ),
        ("insert into v2 select 2, 'sel' returning *", "2|sel"),
        (
            "insert into v2 (label, key) values ('c', 7) returning v2, key",
            "(7,c)|7",
        ),
        (
            "insert into v2 values (2, 'up') on conflict (key) do update set label = excluded.label || v2.label returning *, old.label, new.key",
            "2|upsel|sel|2",
        ),
        (
            "insert into v2 (key, hid) values (9, 'x')",
            "ERROR:  42703: column \"hid\" of relation \"v2\" does not exist",
        ),
        (
            "insert into v4 (id, ex) values (9, 'x')",
            "ERROR:  0A000: cannot insert into column \"ex\" of view \"v4\"\nDETAIL:  View columns that are not columns of their base relation are not updatable.",
        ),
        (
            "insert into v4 values (9, 'x')",
            "ERROR:  0A000: cannot insert into column \"ex\" of view \"v4\"\nDETAIL:  View columns that are not columns of their base relation are not updatable.",
        ),
        (
            "update v4 set ex = 'x'",
            "ERROR:  0A000: cannot update column \"ex\" of view \"v4\"\nDETAIL:  View columns that are not columns of their base relation are not updatable.",
        ),
        (
            "update v4 set n = n + 1 where ex = 'sel!' returning *, ex::text, upper(ex), old.ex, new.ex",
            "",
        ),
        (
            "update v6 set id = id + 100 where e2 = 'c!' returning *",
            "c!|103\nc!|107",
        ),
        (
            "delete from v6 where e2 like '%!' and id > 100 returning *",
            "c!|103\nc!|107",
        ),
        (
            "merge into v2 using k on key = x when matched then update set label = 'm' returning *",
            "1|1|1|m\n2|2|2|m",
        ),
        (
            "merge into v2 using k on key = x when matched then update set hid = 'm'",
            "ERROR:  42703: column \"hid\" of relation \"v2\" does not exist",
        ),
        (
            "merge into v2 using k on key = x and hid = 'h' when matched then delete",
            "ERROR:  42703: column \"hid\" does not exist",
        ),
        (
            "merge into v2 using k on v2.n = x when matched then delete",
            "ERROR:  42703: column v2.n does not exist",
        ),
        (
            "merge into v2 using (values (20)) s(q) on key = q when not matched then insert values (q, 'mi') returning *",
            "20|20|mi",
        ),
        (
            "merge into v2 using (values (21)) s(q) on key = q when not matched then insert (key, hid) values (q, 'mi')",
            "ERROR:  42703: column \"hid\" of relation \"v2\" does not exist",
        ),
        (
            "select id, st, n, hid from b order by id",
            "1|m|1|h\n2|m|5|h\n20|mi|5|h",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
#[test]
fn sources_hide_and_share_names() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table b (id int primary key, st text, n int default 5)",
            "",
        ),
        ("insert into b values (1,'a',1), (2,'b',2)", ""),
        ("create table lg (x int)", ""),
        (
            "create function wr(i int) returns int language sql as 'insert into lg values (i) returning x + 1'",
            "",
        ),
        (
            "create view r (num, key, label, dbl) as select n, id, st, n * 2 from b",
            "",
        ),
        (
            "update r set label = u.num from unnest(array[1], array['uu']) u(i, num) where key = i returning *, u.i",
            "1|1|uu|2|1|uu|1",
        ),
        (
            "update r set label = 'q' from unnest(array[2]) u(i) where key = i and label = 'b' returning key, i",
            "2|2",
        ),
        ("insert into r values (9, 9) returning *", "9|9||18"),
        (
            "insert into r select 8, 8, 'sel' returning dbl, dbl::text, num::bigint",
            "16|16|8",
        ),
        (
            "update r set num = 3 where key = 1 returning old, new, dbl + 1",
            "(1,1,uu,2)|(3,1,uu,6)|7",
        ),
        (
            "update r set num = 4 where key = 1 returning old.*, new.dbl",
            "3|1|uu|6|8",
        ),
        (
            "update r set label = 'w' where key = 2 returning wr(num), label",
            "3|w",
        ),
        ("select * from lg", "2"),
        ("create table s (key int, z text, num int)", ""),
        ("insert into s values (1, 'S', 70)", ""),
        (
            "merge into r using s on r.key = s.key when matched then update set label = z returning *",
            "1|S|70|4|1|S|8",
        ),
        (
            "merge into r using s on key = s.key when matched then delete",
            "ERROR:  42702: column reference \"key\" is ambiguous",
        ),
        (
            "merge into r using s on r.key = s.key when matched then update set label = num::text",
            "ERROR:  42702: column reference \"num\" is ambiguous",
        ),
        (
            "merge into r x using s r on x.key = r.key when matched then update set label = r.z || r.num returning x.*, r.*",
            "4|1|S70|8|1|S|70",
        ),
        (
            "merge into r using s on r.key = s.key when matched then update set label = s::text returning label, s, r",
            "(1,S,70)|(1,S,70)|(4,1,\"(1,S,70)\",8)",
        ),
        (
            "merge into r using (values (30)) q(k) on key = k when not matched then insert values (3, k) returning *",
            "30|3|30||6",
        ),
        (
            "with u as (update r set label = 'y' where key = 1 returning dbl::text, upper(label)) select u.dbl, u.upper from u",
            "8|Y",
        ),
        ("create view src as select key as skey, z from s", ""),
        (
            "update r set label = z || label from src where key = skey returning *",
            "4|1|Sy|8|1|S",
        ),
        (
            "update r set label = j.value from json_each_text('{\"1\": \"js\"}') j where key::text = j.key returning label, j.key",
            "ERROR:  42702: column reference \"key\" is ambiguous",
        ),
        (
            "update r set label = t.v from json_to_record('{\"a\": 1, \"v\": \"rec\"}') as t(a int, v text) where r.key = a returning label, a",
            "rec|1",
        ),
        (
            "update r set label = g::text from generate_series(1, 1) g where key = g returning label, g",
            "1|1",
        ),
        (
            "select * from b order by id",
            "1|1|4\n2|w|2\n8|sel|8\n9||9\n30||3",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
