//! 9.2.0 — a rule's actions as pg_rules and pg_get_ruledef write them, as
//! PostgreSQL 18.6 does: an untyped string literal or NULL assigned to a
//! column is a constant of the column's type, a literal in an expression is
//! typed as the view deparse types it, a NOTIFY starts its own line, and
//! several actions go one to a line inside the parentheses. SPG wrote the
//! literals as typed in and the actions on one line. Expected text is
//! PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn rule_actions_are_written_as_postgresql_writes_them() {
    let mut e = Engine::new();
    for sql in [
        r#"create type col as enum ('red', 'blue')"#,
        r#"create table t (a int, b text, c col, v varchar(5))"#,
        r#"create table k (i int, bi bigint, n numeric, f float8, v varchar(10), ch char(3), ts timestamp, d date, j jsonb, bo boolean, u uuid, tx text, c col)"#,
        r#"create rule q1 as on insert to t do also insert into k (i, bi, n, f, v, ch, ts, d, j, bo, u, tx) values (1, 2, 3, 4, 'v', 'c', '2020-01-01', '2020-01-02', '{"a":1}', 'true', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 'x')"#,
        r#"create rule q2 as on update to t do also insert into k (i, bi, n, f, tx) values ('5', 1.5, '2.5', 1, 1)"#,
        r#"create rule q3 as on delete to t do also update k set tx = 'z', v = old.b, n = 7, i = old.a + 1 where tx = 'w' and i = old.a"#,
        r#"create rule q4 as on insert to k do also insert into t values (new.i, new.v || 'y')"#,
        r#"create rule q5 as on update to k do instead (insert into t values (1, 'a'); update t set b = 'q'; delete from t where b = 'r'; notify ch)"#,
        r#"create rule q6 as on delete to k do also delete from t where b = old.tx || 's'"#,
        r#"create table lg (m text default 'd', n int, c col)"#,
        r#"create rule n1 as on insert to lg do also notify ch"#,
        r#"create rule n2 as on update to lg do also (notify ch; insert into lg values ('a', 1, 'red'))"#,
        r#"create rule n3 as on delete to lg do instead (notify ch, 'p'; notify ch2)"#,
        r#"create table w (a int)"#,
        r#"create rule p1 as on insert to w do also insert into lg values (null, null, null)"#,
        r#"create rule p2 as on update to w do also insert into lg values (default, 2, 'blue')"#,
        r#"create rule p3 as on delete to w do also insert into lg (m) values ('it''s')"#,
        r#"create rule p4 as on insert to k do also update t set c = 'blue', v = 'abc' where c = 'red' and v = 'x'"#,
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(
            &mut e,
            "SELECT string_agg(definition, E'\n' ORDER BY rulename) FROM pg_rules WHERE schemaname = 'public'"
        ),
        r#"CREATE RULE n1 AS
    ON INSERT TO public.lg DO
 NOTIFY ch;
CREATE RULE n2 AS
    ON UPDATE TO public.lg DO (
 NOTIFY ch;
 INSERT INTO lg (m, n, c)
  VALUES ('a'::text, 1, 'red'::col);
);
CREATE RULE n3 AS
    ON DELETE TO public.lg DO INSTEAD (
 NOTIFY ch, 'p';

 NOTIFY ch2;
);
CREATE RULE p1 AS
    ON INSERT TO public.w DO  INSERT INTO lg (m, n, c)
  VALUES (NULL::text, NULL::integer, NULL::col);
CREATE RULE p2 AS
    ON UPDATE TO public.w DO  INSERT INTO lg (m, n, c)
  VALUES (DEFAULT, 2, 'blue'::col);
CREATE RULE p3 AS
    ON DELETE TO public.w DO  INSERT INTO lg (m)
  VALUES ('it''s'::text);
CREATE RULE p4 AS
    ON INSERT TO public.k DO  UPDATE t SET c = 'blue'::col, v = 'abc'::character varying
  WHERE ((t.c = 'red'::col) AND ((t.v)::text = 'x'::text));
CREATE RULE q1 AS
    ON INSERT TO public.t DO  INSERT INTO k (i, bi, n, f, v, ch, ts, d, j, bo, u, tx)
  VALUES (1, 2, 3, 4, 'v'::character varying, 'c'::bpchar, '2020-01-01 00:00:00'::timestamp without time zone, '2020-01-02'::date, '{"a": 1}'::jsonb, true, 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid, 'x'::text);
CREATE RULE q2 AS
    ON UPDATE TO public.t DO  INSERT INTO k (i, bi, n, f, tx)
  VALUES (5, 1.5, 2.5, 1, 1);
CREATE RULE q3 AS
    ON DELETE TO public.t DO  UPDATE k SET tx = 'z'::text, v = old.b, n = 7, i = (old.a + 1)
  WHERE ((k.tx = 'w'::text) AND (k.i = old.a));
CREATE RULE q4 AS
    ON INSERT TO public.k DO  INSERT INTO t (a, b)
  VALUES (new.i, ((new.v)::text || 'y'::text));
CREATE RULE q5 AS
    ON UPDATE TO public.k DO INSTEAD ( INSERT INTO t (a, b)
  VALUES (1, 'a'::text);
 UPDATE t SET b = 'q'::text;
 DELETE FROM t
  WHERE (t.b = 'r'::text);

 NOTIFY ch;
);
CREATE RULE q6 AS
    ON DELETE TO public.k DO  DELETE FROM t
  WHERE (t.b = (old.tx || 's'::text));"#
    );
    // pg_dump's empty path writes public's type qualified in the WHERE too
    assert_eq!(run(&mut e, "SET search_path = ''"), "");
    assert_eq!(
        run(
            &mut e,
            "SELECT definition FROM pg_rules WHERE rulename = 'p4'"
        ),
        r#"CREATE RULE p4 AS
    ON INSERT TO public.k DO  UPDATE public.t SET c = 'blue'::public.col, v = 'abc'::character varying
  WHERE ((t.c = 'red'::public.col) AND ((t.v)::text = 'x'::text));"#
    );
}
