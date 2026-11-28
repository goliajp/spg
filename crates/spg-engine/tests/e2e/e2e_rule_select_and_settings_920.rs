//! 9.2.0 — a rule action's SELECT, alone or as an INSERT's source, laid
//! out as PostgreSQL 18.6 lays it out (as a view's, every column qualified,
//! an INSERT's source eight further in, its `?column?` unwritten); the two
//! rules PostgreSQL ships on `pg_settings`, and `UPDATE pg_settings`, which
//! they make a `set_config` call. SPG wrote the SELECT on one line, listed
//! neither rule and refused the UPDATE as a missing relation. Expected
//! values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_rule_select_is_laid_out_as_postgresql_lays_it_out() {
    let mut e = Engine::new();
    for sql in [
        "create table lg (m text, n int)",
        "create table lg2 (m text, n int, k int)",
        "create rule s1 as on insert to lg2 do also insert into lg select 'q', 1",
        "create rule s2 as on update to lg2 do also insert into lg select m, n from lg2 where n > new.n order by m limit 3",
        "create rule s3 as on delete to lg2 do also insert into lg (m) select upper(old.m)",
        "create rule s4 as on insert to lg do instead (insert into lg2 select new.m, new.n, 1; select 1)",
        "create table lg3 (a int)",
        "create rule s5 as on update to lg3 do also select m, n from lg where n > old.a",
        "create rule s6 as on insert to lg3 do instead (select m from lg; notify x)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(
            &mut e,
            "SELECT string_agg(definition, E'\\n' ORDER BY rulename) FROM pg_rules WHERE schemaname = 'public'"
        ),
        r#"CREATE RULE s1 AS
    ON INSERT TO public.lg2 DO  INSERT INTO lg (m, n)  SELECT 'q',
            1;
CREATE RULE s2 AS
    ON UPDATE TO public.lg2 DO  INSERT INTO lg (m, n)  SELECT lg2.m,
            lg2.n
           FROM lg2
          WHERE (lg2.n > new.n)
          ORDER BY lg2.m
         LIMIT 3;
CREATE RULE s3 AS
    ON DELETE TO public.lg2 DO  INSERT INTO lg (m)  SELECT upper(old.m) AS upper;
CREATE RULE s4 AS
    ON INSERT TO public.lg DO INSTEAD ( INSERT INTO lg2 (m, n, k)  SELECT new.m,
            new.n,
            1;
 SELECT 1 AS "?column?";
);
CREATE RULE s5 AS
    ON UPDATE TO public.lg3 DO  SELECT lg.m,
    lg.n
   FROM lg
  WHERE (lg.n > old.a);
CREATE RULE s6 AS
    ON INSERT TO public.lg3 DO INSTEAD ( SELECT lg.m
   FROM lg;

 NOTIFY x;
);"#
    );
    // pg_dump's empty path qualifies the relations, the columns keep their names
    assert_eq!(run(&mut e, "SET search_path = ''"), "");
    assert_eq!(
        run(
            &mut e,
            "SELECT definition FROM pg_rules WHERE rulename = 's2'"
        ),
        r#"CREATE RULE s2 AS
    ON UPDATE TO public.lg2 DO  INSERT INTO public.lg (m, n)  SELECT lg2.m,
            lg2.n
           FROM public.lg2
          WHERE (lg2.n > new.n)
          ORDER BY lg2.m
         LIMIT 3;"#
    );
}

#[test]
fn pg_settings_carries_its_rules_and_takes_an_update() {
    let mut e = Engine::new();
    assert_eq!(
        run(
            &mut e,
            "SELECT rulename, ev_type, is_instead FROM pg_rewrite WHERE ev_class = 'pg_settings'::regclass ORDER BY 1"
        ),
        "_RETURN|1|t\npg_settings_n|2|t\npg_settings_u|2|f"
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT pg_get_ruledef(oid) FROM pg_rewrite WHERE rulename = 'pg_settings_u'"
        ),
        "CREATE RULE pg_settings_u AS\n    ON UPDATE TO pg_catalog.pg_settings\n   WHERE (new.name = old.name) DO  SELECT set_config(old.name, new.setting, false) AS set_config;"
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT definition FROM pg_rules WHERE rulename = 'pg_settings_n'"
        ),
        "CREATE RULE pg_settings_n AS\n    ON UPDATE TO pg_catalog.pg_settings DO INSTEAD NOTHING;"
    );
    let hint = |op: &str| {
        format!("HINT:  You need an unconditional ON {op} DO INSTEAD rule with a RETURNING clause.")
    };
    for (sql, want) in [
        ("BEGIN", String::new()),
        (
            "UPDATE pg_settings SET setting = '12MB' WHERE name = 'work_mem'",
            String::new(),
        ),
        ("SHOW work_mem", "12MB".into()),
        ("ROLLBACK", String::new()),
        ("SHOW work_mem", "4MB".into()),
        (
            "UPDATE pg_settings SET setting = '14MB' WHERE name LIKE 'work_m%'",
            String::new(),
        ),
        ("SHOW work_mem", "14MB".into()),
        (
            "UPDATE pg_settings s SET setting = '15MB' WHERE s.name = 'work_mem'",
            String::new(),
        ),
        ("SHOW work_mem", "15MB".into()),
        (
            "UPDATE pg_catalog.pg_settings SET setting = NULL WHERE name = 'work_mem'",
            String::new(),
        ),
        ("SHOW work_mem", "4MB".into()),
        // a name the SET changes is no row of the rule's
        (
            "UPDATE pg_settings SET setting = '2', name = 'other' WHERE name = 'work_mem'",
            String::new(),
        ),
        ("SHOW work_mem", "4MB".into()),
        (
            "UPDATE pg_settings SET setting = '13MB' WHERE name = 'work_mem' RETURNING name",
            format!(
                "ERROR:  0A000: cannot perform UPDATE RETURNING on relation \"pg_settings\"\n{}",
                hint("UPDATE")
            ),
        ),
        (
            "UPDATE pg_settings SET setting = '1' WHERE name = 'server_version'",
            "ERROR:  55P02: parameter \"server_version\" cannot be changed".into(),
        ),
        (
            "UPDATE pg_settings SET nope = '1' WHERE name = 'work_mem'",
            "ERROR:  42703: column \"nope\" of relation \"pg_settings\" does not exist".into(),
        ),
        (
            "UPDATE pg_settings SET setting = 'abc' WHERE name = 'work_mem'",
            "ERROR:  22023: invalid value for parameter \"work_mem\": \"abc\"".into(),
        ),
        // a user rule's refusal is PostgreSQL's 0A000 too
        ("CREATE TABLE rr (a int)", String::new()),
        (
            "CREATE RULE rn AS ON INSERT TO rr DO INSTEAD NOTHING",
            String::new(),
        ),
        (
            "INSERT INTO rr VALUES (1) RETURNING a",
            format!(
                "ERROR:  0A000: cannot perform INSERT RETURNING on relation \"rr\"\n{}",
                hint("INSERT")
            ),
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
