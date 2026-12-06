//! 9.2.0 — a temporary table named like a permanent one does not stand in
//! for it. A write to `public.t` while the session has a temporary `t` was
//! checked against the temporary table's constraints and row security, so
//! the permanent table took rows its CHECK, NOT NULL, keys and policies
//! refuse, `INSERT INTO public.t SELECT …` wrote into the temporary table,
//! and an upsert failed with an internal error (9.1.0 too). The temporary
//! table's own undeclared constraints are named after the table as written
//! (`tq_pkey`), not its stored key. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, steps: &[(&str, &str)]) {
    for (sql, want) in steps {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

#[test]
fn a_write_to_public_t_is_checked_against_public_t() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE TABLE ta (id int PRIMARY KEY, n int NOT NULL, c int CHECK (c > 0), e int)",
                "",
            ),
            (
                "ALTER TABLE ta ADD CONSTRAINT ta_e_excl EXCLUDE USING btree (e WITH =)",
                "",
            ),
            ("CREATE TEMP TABLE ta (id int, n int, c int, e int)", ""),
            (
                "INSERT INTO public.ta (id, n, c) VALUES (1, NULL, 1)",
                "ERROR:  23502: null value in column \"n\" of relation \"ta\" violates not-null constraint\n\
                 DETAIL:  Failing row contains (1, null, 1, null).",
            ),
            (
                "INSERT INTO public.ta (id, n, c) VALUES (2, 1, -1)",
                "ERROR:  23514: new row for relation \"ta\" violates check constraint \"ta_c_check\"\n\
                 DETAIL:  Failing row contains (2, 1, -1, null).",
            ),
            (
                "INSERT INTO public.ta (id, n, c, e) VALUES (6, 1, 1, 9), (7, 1, 1, 10)",
                "",
            ),
            (
                "UPDATE public.ta SET c = -5 WHERE id = 6",
                "ERROR:  23514: new row for relation \"ta\" violates check constraint \"ta_c_check\"\n\
                 DETAIL:  Failing row contains (6, 1, -5, 9).",
            ),
            (
                "UPDATE public.ta SET id = 7 WHERE id = 6",
                "ERROR:  23505: duplicate key value violates unique constraint \"ta_pkey\" on table \"ta\"\n\
                 DETAIL:  Key (id)=(7) already exists.",
            ),
            (
                "UPDATE public.ta SET e = 9 WHERE id = 7",
                "ERROR:  23P01: conflicting key value violates exclusion constraint \"ta_e_excl\" on table \"ta\"\n\
                 DETAIL:  Key (e)=(9) conflicts with existing key (e)=(9).",
            ),
            // the temporary table is the unqualified name's, without the permanent one's rules
            (
                "INSERT INTO ta VALUES (NULL, NULL, -1, 9), (NULL, NULL, -1, 9)",
                "",
            ),
            (
                "SELECT (SELECT count(*) FROM public.ta), (SELECT count(*) FROM ta)",
                "2|2",
            ),
        ],
    );
}

#[test]
fn a_write_to_public_t_lands_in_public_t() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE tb (id int PRIMARY KEY, v text)", ""),
            ("CREATE TEMP TABLE tb (id int PRIMARY KEY, v text)", ""),
            ("INSERT INTO tb VALUES (5, 't5')", ""),
            (
                "INSERT INTO public.tb VALUES (5, 'x') ON CONFLICT (id) DO UPDATE SET v = 'upserted'",
                "",
            ),
            ("INSERT INTO public.tb SELECT 11, 's11'", ""),
            (
                "SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM public.tb",
                "5:x 11:s11",
            ),
            (
                "SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM tb",
                "5:t5",
            ),
            // and the reverse: the temporary table keeps its own NOT NULL
            ("CREATE TEMP TABLE tn (id int, n int NOT NULL)", ""),
            ("CREATE TABLE tn (id int, n int)", ""),
            ("INSERT INTO public.tn VALUES (1, NULL)", ""),
        ],
    );
}

#[test]
fn row_security_on_public_t_holds_beside_a_temporary_t() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE tu (id int, c int, owner text)", ""),
            ("INSERT INTO tu VALUES (1, 1, 'rlsr'), (2, 1, 'other')", ""),
            ("ALTER TABLE tu ENABLE ROW LEVEL SECURITY", ""),
            (
                "CREATE POLICY pu ON tu USING (owner = current_user) WITH CHECK (c > 0)",
                "",
            ),
            ("CREATE ROLE rlsr", ""),
            ("GRANT ALL ON tu TO rlsr", ""),
            ("SET ROLE rlsr", ""),
            ("CREATE TEMP TABLE tu (id int, c int, owner text)", ""),
            (
                "INSERT INTO public.tu VALUES (3, -1, 'rlsr')",
                "ERROR:  42501: new row violates row-level security policy for table \"tu\"",
            ),
            ("UPDATE public.tu SET id = id + 10", ""),
            ("DELETE FROM public.tu WHERE owner = 'other'", ""),
            ("RESET ROLE", ""),
            (
                "SELECT string_agg(id || ':' || owner, ' ' ORDER BY id) FROM public.tu",
                "2:other 11:rlsr",
            ),
        ],
    );
}

#[test]
fn a_temporary_tables_constraints_are_named_as_written() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE TEMP TABLE tq (id int PRIMARY KEY, u int UNIQUE, c int CHECK (c > 0), \
                 n int NOT NULL)",
                "",
            ),
            ("ALTER TABLE tq ADD UNIQUE (n, c)", ""),
            (
                "SELECT string_agg(conname, ' ' ORDER BY conname) FROM pg_constraint \
                 WHERE conrelid = 'tq'::regclass",
                "tq_c_check tq_id_not_null tq_n_c_key tq_n_not_null tq_pkey tq_u_key",
            ),
            (
                "INSERT INTO tq VALUES (1, 1, -1, 1)",
                "ERROR:  23514: new row for relation \"tq\" violates check constraint \"tq_c_check\"\n\
                 DETAIL:  Failing row contains (1, 1, -1, 1).",
            ),
            (
                "INSERT INTO tq VALUES (2, 1, 1, NULL)",
                "ERROR:  23502: null value in column \"n\" of relation \"tq\" violates not-null constraint\n\
                 DETAIL:  Failing row contains (2, 1, 1, null).",
            ),
        ],
    );
}

#[test]
fn an_upsert_into_public_t_resolves_against_public_t() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE TABLE ua (id int PRIMARY KEY, a int, b int, e int, v text, UNIQUE (a, b))",
                "",
            ),
            (
                "ALTER TABLE ua ADD CONSTRAINT ua_e_excl EXCLUDE USING btree (e WITH =)",
                "",
            ),
            (
                "CREATE UNIQUE INDEX ua_v_ix ON ua (v) WHERE v <> 'skip'",
                "",
            ),
            ("INSERT INTO ua VALUES (5, 1, 1, 1, 'p5')", ""),
            // its columns in another order, and no key or rule of its own
            (
                "CREATE TEMP TABLE ua (v text, e int, b int, a int, id int)",
                "",
            ),
            (
                "INSERT INTO ua VALUES ('t5', 50, 51, 52, 5), ('t6', 60, 61, 62, 6)",
                "",
            ),
            (
                "INSERT INTO public.ua VALUES (5, 9, 9, 9, 'x') ON CONFLICT (id) DO UPDATE SET v = 'upserted'",
                "",
            ),
            (
                "INSERT INTO public.ua VALUES (7, 1, 1, 7, 'y') ON CONFLICT (a, b) DO UPDATE SET v = ua.v || '+ab'",
                "",
            ),
            (
                "INSERT INTO public.ua VALUES (8, 3, 3, 8, 'upserted+ab') ON CONFLICT (v) WHERE v <> 'skip' \
                 DO UPDATE SET v = excluded.v || '!'",
                "",
            ),
            (
                "INSERT INTO public.ua VALUES (9, 4, 4, 1, 'z')",
                "ERROR:  23P01: conflicting key value violates exclusion constraint \"ua_e_excl\" on table \"ua\"\n\
                 DETAIL:  Key (e)=(1) conflicts with existing key (e)=(1).",
            ),
            (
                "INSERT INTO public.ua VALUES (10, 5, 5, 50, 'skip'), (11, 6, 6, 51, 'skip')",
                "",
            ),
            (
                "SELECT string_agg(id || ':' || e || ':' || v, ' ' ORDER BY id) FROM public.ua",
                "5:1:upserted+ab! 10:50:skip 11:51:skip",
            ),
            (
                "SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM ua",
                "5:t5 6:t6",
            ),
        ],
    );
}

#[test]
fn a_temporary_tables_violations_name_it_as_written() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE TEMP TABLE tk (a int UNIQUE, UNIQUE NULLS NOT DISTINCT (a))",
                "",
            ),
            (
                "SELECT string_agg(conname, ' ' ORDER BY conname) FROM pg_constraint \
                 WHERE conrelid = 'tk'::regclass AND contype = 'u'",
                "tk_a_key tk_a_key1",
            ),
            (
                "CREATE TEMP TABLE tx (e int, u int UNIQUE, CONSTRAINT tx_e_excl EXCLUDE USING btree (e WITH =))",
                "",
            ),
            ("INSERT INTO tx VALUES (1, 1)", ""),
            (
                "INSERT INTO tx VALUES (1, 2)",
                "ERROR:  23P01: conflicting key value violates exclusion constraint \"tx_e_excl\" on table \"tx\"\n\
                 DETAIL:  Key (e)=(1) conflicts with existing key (e)=(1).",
            ),
            (
                "INSERT INTO tx VALUES (2, 1)",
                "ERROR:  23505: duplicate key value violates unique constraint \"tx_u_key\" on table \"tx\"\n\
                 DETAIL:  Key (u)=(1) already exists.",
            ),
            ("CREATE TEMP TABLE tp (id int PRIMARY KEY)", ""),
            ("CREATE TEMP TABLE tr (p int REFERENCES tp)", ""),
            (
                "INSERT INTO tr VALUES (3)",
                "ERROR:  23503: insert or update on table \"tr\" violates foreign key constraint \"tr_p_fkey\"\n\
                 DETAIL:  Key (p)=(3) is not present in table \"tp\".",
            ),
            ("INSERT INTO tp VALUES (1)", ""),
            ("INSERT INTO tr VALUES (1)", ""),
            (
                "DELETE FROM tp",
                "ERROR:  23503: update or delete on table \"tp\" violates foreign key constraint \"tr_p_fkey\" on table \"tr\"\n\
                 DETAIL:  Key (id)=(1) is still referenced from table \"tr\".",
            ),
            ("CREATE ROLE rlsq", ""),
            ("SET ROLE rlsq", ""),
            ("CREATE TEMP TABLE tl (id int, c int)", ""),
            ("ALTER TABLE tl ENABLE ROW LEVEL SECURITY", ""),
            ("ALTER TABLE tl FORCE ROW LEVEL SECURITY", ""),
            ("CREATE POLICY pl ON tl USING (true) WITH CHECK (c > 0)", ""),
            (
                "INSERT INTO tl VALUES (1, -1)",
                "ERROR:  42501: new row violates row-level security policy for table \"tl\"",
            ),
            ("SET row_security = off", ""),
            (
                "SELECT * FROM tl",
                "ERROR:  42501: query would be affected by row-level security policy for table \"tl\"\n\
                 HINT:  To disable the policy for the table's owner, use ALTER TABLE NO FORCE ROW LEVEL SECURITY.",
            ),
            (
                "UPDATE tl SET c = 1",
                "ERROR:  42501: query would be affected by row-level security policy for table \"tl\"\n\
                 HINT:  To disable the policy for the table's owner, use ALTER TABLE NO FORCE ROW LEVEL SECURITY.",
            ),
            (
                "DELETE FROM tl",
                "ERROR:  42501: query would be affected by row-level security policy for table \"tl\"\n\
                 HINT:  To disable the policy for the table's owner, use ALTER TABLE NO FORCE ROW LEVEL SECURITY.",
            ),
        ],
    );
}

#[test]
fn an_upsert_arbiter_is_public_ts() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE TABLE ub (id int PRIMARY KEY, k text, d int UNIQUE DEFERRABLE, v text)",
                "",
            ),
            ("CREATE UNIQUE INDEX ub_lk ON ub (lower(k))", ""),
            ("CREATE UNIQUE INDEX ub_v ON ub (v)", ""),
            ("INSERT INTO ub VALUES (1, 'Ab', 1, 'one')", ""),
            ("CREATE TEMP TABLE ub (v text, k text, d int, id int)", ""),
            ("INSERT INTO ub VALUES ('one', 'ab', 1, 1)", ""),
            (
                "INSERT INTO public.ub VALUES (1, 'x', 9, 'x') ON CONFLICT ON CONSTRAINT ub_pkey \
                 DO UPDATE SET v = 'by-name'",
                "",
            ),
            (
                "INSERT INTO public.ub VALUES (2, 'AB', 2, 'two') ON CONFLICT (lower(k)) \
                 DO UPDATE SET v = 'by-expr'",
                "",
            ),
            (
                "INSERT INTO public.ub VALUES (3, 'c', 1, 'three') ON CONFLICT (d) DO NOTHING",
                "ERROR:  55000: ON CONFLICT does not support deferrable unique constraints/exclusion \
                 constraints as arbiters",
            ),
            (
                "INSERT INTO public.ub VALUES (4, 'd', 4, 'by-expr')",
                "ERROR:  23505: duplicate key value violates unique constraint \"ub_v\" on table \"ub\"\n\
                 DETAIL:  Key (v)=(by-expr) already exists.",
            ),
            (
                "SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM public.ub",
                "1:by-expr",
            ),
        ],
    );
}

#[test]
fn temporary_and_permanent_tables_stay_apart() {
    let mut e = Engine::new();
    let temp_only =
        "ERROR:  42P16: constraints on temporary tables may reference only temporary tables";
    let perm_only =
        "ERROR:  42P16: constraints on permanent tables may reference only permanent tables";
    let no_move = "ERROR:  0A000: cannot move objects into or out of temporary schemas";
    all(
        &mut e,
        &[
            ("CREATE TABLE pr (id int PRIMARY KEY)", ""),
            ("CREATE TEMP TABLE tp (id int PRIMARY KEY)", ""),
            ("CREATE TEMP TABLE t1 (a int REFERENCES pr)", temp_only),
            ("CREATE TABLE p1 (a int REFERENCES tp)", perm_only),
            ("CREATE TEMP TABLE t2 (a int)", ""),
            (
                "ALTER TABLE t2 ADD FOREIGN KEY (a) REFERENCES pr",
                temp_only,
            ),
            ("CREATE TABLE p2 (a int)", ""),
            (
                "ALTER TABLE p2 ADD FOREIGN KEY (a) REFERENCES tp",
                perm_only,
            ),
            ("CREATE TEMP TABLE t3 (a int REFERENCES tp)", ""),
            ("CREATE SCHEMA mv", ""),
            ("ALTER TABLE tp SET SCHEMA mv", no_move),
            ("ALTER TABLE pr SET SCHEMA pg_temp", no_move),
            ("CREATE TEMP SEQUENCE tsq", ""),
            ("ALTER SEQUENCE tsq SET SCHEMA mv", no_move),
            ("CREATE TEMP VIEW tv AS SELECT 1", ""),
            ("ALTER VIEW tv SET SCHEMA mv", no_move),
            ("CREATE SEQUENCE psq", ""),
            ("ALTER SEQUENCE psq SET SCHEMA pg_temp", no_move),
            ("ALTER TABLE pr SET SCHEMA mv", ""),
        ],
    );
    // the session's namespace by its own name too
    let own = run(&mut e, "SELECT pg_my_temp_schema()::regnamespace");
    assert!(own.starts_with("pg_temp_"), "{own}");
    assert_eq!(
        run(&mut e, &format!("ALTER TABLE mv.pr SET SCHEMA {own}")),
        no_move
    );
}

#[test]
fn a_temporary_tables_index_and_sequences_are_listed_as_temporary() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE TEMP TABLE r1 (id serial PRIMARY KEY, b int, g int GENERATED ALWAYS AS IDENTITY)",
                "",
            ),
            ("CREATE INDEX i1 ON r1 (b)", ""),
            ("ALTER TABLE r1 RENAME CONSTRAINT r1_pkey TO r1_pk", ""),
            (
                "ALTER TABLE r1 RENAME CONSTRAINT nosuch TO x",
                "ERROR:  42704: constraint \"nosuch\" for table \"r1\" does not exist",
            ),
            (
                "SELECT string_agg(relname || ':' || relpersistence::text, ' ' ORDER BY relname) FROM pg_class \
                 WHERE relname IN ('i1', 'r1_pk', 'r1', 'r1_id_seq', 'r1_g_seq')",
                "i1:t r1:t r1_g_seq:t r1_id_seq:t r1_pk:t",
            ),
            (
                "SELECT pg_get_serial_sequence('r1', 'id'), pg_get_serial_sequence('r1', 'g')",
                "pg_temp.r1_id_seq|pg_temp.r1_g_seq",
            ),
            ("CREATE TEMP TABLE \"Q x\" (id serial)", ""),
            (
                "SELECT pg_get_serial_sequence('\"Q x\"', 'id')",
                "pg_temp.\"Q x_id_seq\"",
            ),
        ],
    );
}

#[test]
fn a_partition_or_inheritance_child_beside_a_temporary_namesake_is_reached() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE p (id int, k int) PARTITION BY RANGE (k)", ""),
            (
                "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10)",
                "",
            ),
            (
                "CREATE TABLE p2 PARTITION OF p FOR VALUES FROM (10) TO (20)",
                "",
            ),
            ("CREATE TEMP TABLE p1 (id int, k int)", ""),
            ("INSERT INTO p VALUES (1, 5), (2, 15)", ""),
            ("UPDATE p SET k = 6 WHERE id = 2", ""),
            ("DELETE FROM p WHERE id = 1", ""),
            ("SELECT id, k FROM public.p1", "2|6"),
            ("SELECT id, k FROM p", "2|6"),
            ("SELECT count(*) FROM p1", "0"),
            // a row moves out of the shadowed partition, and back in when the move fails
            ("INSERT INTO p VALUES (3, 4), (4, 3)", ""),
            ("UPDATE p SET k = 14 WHERE id = 3", ""),
            (
                "UPDATE p SET k = 50 WHERE id = 4",
                "ERROR:  23514: no partition of relation \"p\" found for row\nDETAIL:  Partition key of the failing row contains (k) = (50).",
            ),
            (
                "SELECT string_agg(tableoid::regclass || ':' || id || ':' || k, ' ' ORDER BY id) FROM p",
                "public.p1:2:6 p2:3:14 public.p1:4:3",
            ),
            ("SELECT count(*) FROM p1", "0"),
            ("CREATE TABLE ip (id int, k int)", ""),
            ("CREATE TABLE ic (extra int) INHERITS (ip)", ""),
            ("INSERT INTO ip VALUES (1, 1)", ""),
            ("INSERT INTO ic VALUES (2, 2, 9)", ""),
            ("CREATE TEMP TABLE ic (id int, k int, extra int)", ""),
            ("INSERT INTO ic VALUES (3, 3, 3)", ""),
            ("UPDATE ip SET k = k + 10", ""),
            ("DELETE FROM ip WHERE id = 2", ""),
            (
                "SELECT string_agg(id || ':' || k, ' ' ORDER BY id) FROM ip",
                "1:11",
            ),
            ("SELECT count(*) FROM public.ic", "0"),
            ("SELECT id, k FROM ic", "3|3"),
        ],
    );
}

#[test]
fn the_owner_refused_under_force_is_pointed_at_no_force() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE ROLE rso", ""),
            ("CREATE ROLE rsu", ""),
            ("CREATE TABLE rt (id int, c int)", ""),
            ("ALTER TABLE rt OWNER TO rso", ""),
            ("GRANT ALL ON rt TO rsu", ""),
            ("ALTER TABLE rt ENABLE ROW LEVEL SECURITY", ""),
            ("CREATE POLICY pr ON rt USING (true)", ""),
            ("SET ROLE rsu", ""),
            ("SET row_security = off", ""),
            (
                "SELECT * FROM rt",
                "ERROR:  42501: query would be affected by row-level security policy for table \"rt\"",
            ),
            ("RESET ROLE", ""),
            ("ALTER TABLE rt FORCE ROW LEVEL SECURITY", ""),
            ("SET ROLE rso", ""),
            (
                "SELECT * FROM rt",
                "ERROR:  42501: query would be affected by row-level security policy for table \"rt\"\n\
                 HINT:  To disable the policy for the table's owner, use ALTER TABLE NO FORCE ROW LEVEL SECURITY.",
            ),
        ],
    );
}

#[test]
fn temporary_table_foreign_key_can_reference_its_own_schema() {
    let mut e = spg_engine::Engine::new();
    for sql in [
        "CREATE TABLE temp_ref (id int PRIMARY KEY)",
        "INSERT INTO temp_ref VALUES (90)",
        "CREATE TEMP TABLE temp_ref (id int PRIMARY KEY, parent int REFERENCES pg_temp.temp_ref(id))",
        "INSERT INTO pg_temp.temp_ref VALUES (1, NULL), (2, 1)",
        "CREATE TABLE pg_temp.temp_ref_implicit (id int PRIMARY KEY, parent int REFERENCES pg_temp.temp_ref_implicit)",
        "INSERT INTO pg_temp.temp_ref_implicit VALUES (1, NULL), (2, 1)",
    ] {
        e.execute(sql).unwrap();
    }
    let err = e
        .execute("INSERT INTO pg_temp.temp_ref VALUES (3, 90)")
        .unwrap_err();
    assert!(
        err.to_string().contains("violates foreign key constraint"),
        "{err}"
    );
}
