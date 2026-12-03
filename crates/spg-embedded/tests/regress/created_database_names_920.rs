//! 9.2.0 — names in a database made by CREATE DATABASE resolve as in the
//! datadir's own: `'public.p_pkey'::regclass` and `'di'::regclass` find
//! the index, `ALTER INDEX ti RENAME TO ti2` renames this database's index
//! even when another database has one of either name, and a sequence a
//! default names is written with its schema when the path does not reach
//! it. An index's key had dropped its table's database, the rename looked
//! for the name in every database's tables, and an exactly named sequence
//! was not found. Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn rows(db: &mut Database, sql: &str) -> Vec<String> {
    db.query(sql)
        .unwrap()
        .into_iter()
        .map(|r| {
            r.iter()
                .map(|v| match v {
                    Value::Text(s) => s.to_string(),
                    other => spg_engine::eval::value_to_text(other),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn names_in_a_created_database_resolve_there() {
    let mut db = Database::open_in_memory();
    // the datadir's own database holds indexes of the same names
    for sql in [
        "CREATE TABLE p (k int PRIMARY KEY, t text)",
        "CREATE INDEX ti ON p (t)",
        "CREATE INDEX ti2 ON p (k)",
    ] {
        db.execute(sql).unwrap();
    }
    db.execute("CREATE DATABASE x1").unwrap();
    db.execute("SET spg.database = 'x1'").unwrap();
    for sql in [
        "CREATE TABLE p (k int PRIMARY KEY, t text)",
        "CREATE INDEX di ON p (t)",
        "CREATE INDEX ti ON p (t)",
    ] {
        db.execute(sql).unwrap();
    }
    assert_eq!(
        rows(
            &mut db,
            "SELECT 'p_pkey'::regclass::text, 'public.p_pkey'::regclass::text"
        ),
        ["p_pkey|p_pkey"]
    );
    assert_eq!(
        rows(&mut db, "SELECT pg_get_indexdef('di'::regclass)"),
        ["CREATE INDEX di ON public.p USING btree (t)"]
    );
    db.execute("ALTER INDEX ti RENAME TO ti2").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT relname FROM pg_class WHERE relname IN ('ti', 'ti2') ORDER BY 1"
        ),
        ["ti2"]
    );
    db.execute("DROP INDEX public.di").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT count(*) FROM pg_class WHERE relname = 'di'"
        ),
        ["0"]
    );
    db.execute("CREATE SEQUENCE s").unwrap();
    db.execute("CREATE TABLE e (k int DEFAULT nextval('s'))")
        .unwrap();
    db.execute("CREATE SCHEMA a").unwrap();
    db.execute("SET search_path = a").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'public.e'::regclass"
        ),
        ["nextval('public.s'::regclass)"]
    );
    // the other database's indexes are as they were
    db.execute("SET spg.database = 'postgres'").unwrap();
    db.execute("SET search_path = public").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT relname FROM pg_class WHERE relname IN ('ti', 'ti2') ORDER BY 1"
        ),
        ["ti", "ti2"]
    );
}

#[test]
fn a_serial_sequence_is_altered_in_its_own_database() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    // the default database's serial of the same name comes first
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE TABLE ts (a serial, b int)",
            "ALTER SEQUENCE IF EXISTS ts_a_seq RESTART 5",
            "INSERT INTO ts (b) VALUES (1)",
            "ALTER SEQUENCE ts_a_seq INCREMENT 2",
            "INSERT INTO ts (b) VALUES (2)",
            "CREATE TABLE tr (a serial)",
            "ALTER SEQUENCE tr_a_seq RENAME TO tr_s2",
            "CREATE SEQUENCE q",
            "ALTER SEQUENCE q RENAME TO q2",
            "CREATE SCHEMA sq",
            "CREATE SEQUENCE sq.q",
            "ALTER SEQUENCE sq.q RENAME TO q3",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(
            rows(&mut db, "SELECT nextval('tr_s2')"),
            ["1"],
            "{database}"
        );
        assert_eq!(rows(&mut db, "SELECT nextval('q2')"), ["1"], "{database}");
        assert_eq!(
            rows(
                &mut db,
                "SELECT n.nspname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relname = 'q3'"
            ),
            ["sq"],
            "{database}"
        );
        assert_eq!(
            rows(
                &mut db,
                "SELECT string_agg(a::text, ',' ORDER BY a) FROM ts"
            ),
            ["5,7"],
            "{database}"
        );
    }
}

#[test]
fn a_table_in_information_schema_stays_there_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE TABLE information_schema.ct (a int)",
            "INSERT INTO information_schema.ct VALUES (1)",
            "CREATE VIEW information_schema.cv AS SELECT 1 AS x",
            "CREATE SCHEMA sv",
            "CREATE VIEW sv.v AS SELECT 2 AS y",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(
            rows(&mut db, "SELECT a FROM information_schema.ct"),
            ["1"],
            "{database}"
        );
        assert_eq!(
            rows(
                &mut db,
                "SELECT n.nspname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relname = 'ct'"
            ),
            ["information_schema"],
            "{database}"
        );
        let err = db.query("SELECT count(*) FROM ct").unwrap_err().to_string();
        assert!(
            err.contains("relation \"ct\" does not exist"),
            "{database}: {err}"
        );
        assert_eq!(
            rows(&mut db, "SELECT x FROM information_schema.cv"),
            ["1"],
            "{database}"
        );
        for sql in [
            "DROP TABLE information_schema.ct",
            "DROP VIEW information_schema.cv",
            "DROP VIEW sv.v",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
    }
}

#[test]
fn a_second_primary_key_is_refused_naming_the_table() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE sa.p1 (a int PRIMARY KEY)",
            "CREATE TABLE p1 (a int PRIMARY KEY)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        for sql in [
            "ALTER TABLE sa.p1 ADD PRIMARY KEY (a)",
            "ALTER TABLE p1 ADD CONSTRAINT p1x PRIMARY KEY (a)",
        ] {
            let err = db.execute(sql).unwrap_err().to_string();
            assert!(
                err.contains("multiple primary keys for table \"p1\" are not allowed"),
                "{database}: {sql}: {err}"
            );
        }
    }
}

#[test]
fn a_dependent_of_a_text_search_configuration_is_named_bare() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE TEXT SEARCH CONFIGURATION mys (COPY = simple)",
            "CREATE TABLE d (t text)",
            "CREATE VIEW v AS SELECT to_tsvector('mys'::regconfig, t) AS tv FROM d",
            "CREATE INDEX di ON d (to_tsvector('mys'::regconfig, t))",
            "CREATE SCHEMA s2",
            "ALTER TEXT SEARCH CONFIGURATION mys SET SCHEMA s2",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        let err = db
            .execute("DROP TEXT SEARCH CONFIGURATION s2.mys")
            .unwrap_err()
            .to_string();
        for want in [
            "view v depends on text search configuration s2.mys",
            "index di depends on text search configuration s2.mys",
        ] {
            assert!(err.contains(want), "{database}: {err}");
        }
    }
}

#[test]
fn a_user_operator_moves_and_is_depended_on_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA s",
            "CREATE TABLE tt (a int)",
            "INSERT INTO tt VALUES (1)",
            "CREATE FUNCTION s.op(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 - $2 $$",
            "CREATE OPERATOR s.### (LEFTARG = int, RIGHTARG = int, FUNCTION = s.op)",
            "CREATE VIEW v3 AS SELECT a OPERATOR(s.###) 5 AS o FROM tt",
            "CREATE SCHEMA s2",
            "ALTER OPERATOR s.### (int, int) SET SCHEMA s2",
            "CREATE FUNCTION pop(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * $2 $$",
            "CREATE OPERATOR %% (LEFTARG = int, RIGHTARG = int, FUNCTION = pop)",
            "CREATE MATERIALIZED VIEW mv4 AS SELECT a %% 3 AS p FROM tt",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(rows(&mut db, "SELECT o FROM v3"), ["-4"], "{database}");
        for (sql, want) in [
            (
                "DROP OPERATOR s2.### (int, int)",
                "view v3 depends on operator s2.###(integer,integer)",
            ),
            (
                "DROP OPERATOR %% (int, int)",
                "materialized view mv4 depends on operator %%(integer,integer)",
            ),
        ] {
            let err = db
                .execute(sql)
                .err()
                .unwrap_or_else(|| panic!("{database}: {sql}: accepted"))
                .to_string();
            assert!(err.contains(want), "{database}: {sql}: {err}");
        }
    }
}

#[test]
fn another_databases_view_does_not_hold_an_operator() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA s",
            "CREATE FUNCTION s.op(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 - $2 $$",
            "CREATE OPERATOR s.### (LEFTARG = int, RIGHTARG = int, FUNCTION = s.op)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
    }
    db.execute("SET spg.database = 'postgres'").unwrap();
    db.execute("CREATE VIEW v3 AS SELECT 1 OPERATOR(s.###) 5 AS o")
        .unwrap();
    db.execute("SET spg.database = 'x1'").unwrap();
    db.execute("DROP OPERATOR s.### (int, int)")
        .unwrap_or_else(|e| panic!("x1: {e}"));
}

#[test]
fn a_missing_trigger_is_refused_naming_the_table() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE sa.t (id int)",
            "CREATE TABLE t (id int)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        for (sql, want) in [
            (
                "ALTER TABLE sa.t ENABLE TRIGGER nosuch",
                "trigger \"nosuch\" for table \"t\" does not exist",
            ),
            (
                "ALTER TABLE t DISABLE TRIGGER always",
                "trigger \"always\" for table \"t\" does not exist",
            ),
        ] {
            let err = db.execute(sql).unwrap_err().to_string();
            assert!(err.contains(want), "{database}: {sql}: {err}");
        }
    }
}

#[test]
fn a_written_sequence_is_drawn_under_an_empty_path_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE SEQUENCE public.sq",
            "CREATE SEQUENCE sa.sq",
            "SELECT pg_catalog.set_config('search_path', '', false)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        for (sql, want) in [
            ("SELECT pg_catalog.setval('public.sq', 3, true)", "3"),
            ("SELECT pg_catalog.setval('sa.sq', 7, true)", "7"),
            (
                "SELECT nextval('public.sq') || '|' || nextval('sa.sq')",
                "4|8",
            ),
        ] {
            assert_eq!(rows(&mut db, sql), [want], "{database}: {sql}");
        }
    }
}

#[test]
fn explain_names_the_index_and_table_bare_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE p1 (id int PRIMARY KEY, s text)",
            "CREATE TABLE sa.p2 (id int PRIMARY KEY, s text)",
            "INSERT INTO p1 VALUES (1, 'a'), (5, 'x5')",
            "INSERT INTO sa.p2 VALUES (1, 'a'), (5, 'x5')",
            "SET enable_seqscan = off",
            "SET enable_sort = off",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        for (sql, want) in [
            (
                "EXPLAIN (COSTS OFF) SELECT * FROM p1 WHERE id = 5 AND s = 'x5'",
                "Index Scan using p1_pkey on p1",
            ),
            (
                "EXPLAIN (COSTS OFF) SELECT * FROM sa.p2 WHERE id = 5",
                "Index Scan using p2_pkey on p2",
            ),
            (
                "EXPLAIN (COSTS OFF) SELECT * FROM sa.p2 ORDER BY id",
                "Index Scan using p2_pkey on p2",
            ),
        ] {
            assert_eq!(rows(&mut db, sql)[0], want, "{database}: {sql}");
        }
    }
}

#[test]
fn a_table_moves_schema_and_keeps_its_publication_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA ps",
            "CREATE TABLE ps.t3 (a int)",
            "CREATE TABLE u (a int)",
            "INSERT INTO u VALUES (1)",
            "CREATE PUBLICATION p FOR TABLE u",
            "ALTER TABLE ps.t3 SET SCHEMA public",
            "ALTER TABLE u SET SCHEMA ps",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        for (sql, want) in [
            (
                "SELECT n.nspname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relname = 't3'",
                "public",
            ),
            (
                "SELECT schemaname || '.' || tablename FROM pg_publication_tables WHERE pubname = 'p'",
                "ps.u",
            ),
            ("SELECT count(*) FROM ps.u", "1"),
        ] {
            assert_eq!(rows(&mut db, sql), [want], "{database}: {sql}");
        }
    }
}

#[test]
fn a_role_setting_names_the_datadirs_database_from_a_created_one() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute("SET spg.database = 'postgres'").unwrap();
        db.execute("CREATE ROLE bob").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute("ALTER ROLE bob IN DATABASE postgres SET work_mem = '1MB'")
            .unwrap_or_else(|e| panic!("{database}: {e}"));
        assert_eq!(
            rows(
                &mut db,
                "SELECT (setdatabase <> 0)::text || '|' || setconfig::text FROM pg_db_role_setting \
                 WHERE setrole = 'bob'::regrole"
            ),
            ["true|{work_mem=1MB}"],
            "{database}"
        );
        let err = db
            .execute("ALTER ROLE bob IN DATABASE nosuch SET work_mem = '1MB'")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("database \"nosuch\" does not exist"),
            "{database}: {err}"
        );
    }
}

#[test]
fn show_index_lists_a_tables_keys_in_a_created_database_as_in_the_datadirs() {
    let listing = |database: &str| {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute(
            "CREATE TABLE t (id int PRIMARY KEY, s varchar(20), n int, m int, UNIQUE (s), KEY (m))",
        )
        .unwrap();
        db.execute("CREATE INDEX t_n ON t (n)").unwrap();
        db.execute("ALTER TABLE t ADD INDEX (s)").unwrap();
        db.execute("CREATE TABLE t2 (a int)").unwrap();
        let mut out = rows(&mut db, "SHOW INDEX FROM t");
        out.extend(rows(&mut db, "SHOW TABLES"));
        out.extend(rows(&mut db, "SHOW CREATE TABLE t"));
        out
    };
    let datadir = listing("postgres");
    assert_eq!(datadir.len(), 8, "{datadir:?}");
    assert!(datadir[7].contains("KEY `t_m_idx` (`m`)"), "{datadir:?}");
    assert_eq!(listing("x1"), datadir);
}

#[test]
fn pg_rules_lists_this_databases_rules_by_schema_and_table() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE sa.t (a int)",
            "CREATE TABLE t (a int)",
            "CREATE TABLE lg (x int)",
            "CREATE RULE rk AS ON INSERT TO sa.t DO ALSO INSERT INTO lg VALUES (1)",
            "CREATE RULE rl AS ON INSERT TO t DO ALSO INSERT INTO lg VALUES (2)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        // the other database has rules of these names too
        assert_eq!(
            rows(
                &mut db,
                "SELECT schemaname || '.' || tablename || ':' || rulename FROM pg_rules \
                 WHERE tablename = 't' ORDER BY 1"
            ),
            ["public.t:rl", "sa.t:rk"],
            "{database}"
        );
        // a rule fires in its own database alone, the other's of the same name
        // and table aside, and is renamed and dropped from here
        db.execute("INSERT INTO sa.t VALUES (0)").unwrap();
        db.execute("INSERT INTO t VALUES (0)").unwrap();
        assert_eq!(
            rows(&mut db, "SELECT count(*) FROM lg"),
            ["2"],
            "{database}"
        );
        for sql in [
            "ALTER RULE rk ON sa.t RENAME TO rk2",
            "DROP RULE rk2 ON sa.t",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(
            rows(
                &mut db,
                "SELECT rulename FROM pg_rules WHERE tablename = 't'"
            ),
            ["rl"],
            "{database}"
        );
    }
}

#[test]
fn a_rule_and_an_index_in_another_schema_are_named_as_pg_dump_reads_them() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE sa.rt (a int)",
            "CREATE TABLE rlog (x int)",
            "CREATE RULE rk AS ON INSERT TO sa.rt DO ALSO INSERT INTO rlog VALUES (1)",
            "CREATE TABLE sa.u (id int)",
            "CREATE INDEX ON sa.u (id)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        let def = rows(
            &mut db,
            "SELECT definition FROM pg_rules WHERE rulename = 'rk'",
        );
        assert!(
            def[0].contains("ON INSERT TO sa.rt DO"),
            "{database}: {def:?}"
        );
        assert_eq!(
            rows(
                &mut db,
                "SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = 'sa' AND c.relkind = 'i'"
            ),
            ["u_id_idx"],
            "{database}"
        );
    }
}

#[test]
fn a_rules_actions_name_their_tables_as_the_path_reaches_them() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE t (a int, id int)",
            "CREATE TABLE lg (x int)",
            "CREATE TABLE sa.lg2 (x int)",
            "CREATE RULE ri AS ON UPDATE TO t DO ALSO UPDATE lg SET x = new.a WHERE x = old.id",
            "CREATE RULE rd AS ON DELETE TO t DO ALSO DELETE FROM sa.lg2 WHERE x = old.a",
            "CREATE RULE rn AS ON INSERT TO t DO ALSO INSERT INTO sa.lg2 VALUES (new.a)",
            "CREATE RULE ru AS ON UPDATE TO t DO ALSO UPDATE sa.lg2 SET x = new.a WHERE x = old.id",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        let defs = |db: &mut Database| {
            rows(
                db,
                "SELECT definition FROM pg_catalog.pg_rules WHERE tablename = 't' ORDER BY rulename",
            )
        };
        let reached = defs(&mut db);
        assert_eq!(
            reached,
            [
                "CREATE RULE rd AS\n    ON DELETE TO public.t DO  DELETE FROM sa.lg2\n  WHERE (lg2.x = old.a);",
                "CREATE RULE ri AS\n    ON UPDATE TO public.t DO  UPDATE lg SET x = new.a\n  WHERE (lg.x = old.id);",
                "CREATE RULE rn AS\n    ON INSERT TO public.t DO  INSERT INTO sa.lg2 (x)\n  VALUES (new.a);",
                "CREATE RULE ru AS\n    ON UPDATE TO public.t DO  UPDATE sa.lg2 SET x = new.a\n  WHERE (lg2.x = old.id);",
            ],
            "{database}"
        );
        // pg_dump reads them under an empty path
        db.execute("SET search_path = ''").unwrap();
        assert!(
            defs(&mut db)[1].contains("DO  UPDATE public.lg SET x = new.a"),
            "{database}"
        );
    }
}
