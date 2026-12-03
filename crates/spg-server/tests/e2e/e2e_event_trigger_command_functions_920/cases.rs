//! Commands and what the three event triggers raise for them on PostgreSQL
//! 18.6, TOAST tables aside.

/// The triggers.
pub(super) const SETUP: [&str; 6] = [
    "CREATE FUNCTION cmds() RETURNS event_trigger LANGUAGE plpgsql AS $$ DECLARE r record; BEGIN FOR r IN SELECT * FROM pg_event_trigger_ddl_commands() WHERE schema_name IS DISTINCT FROM 'pg_toast' LOOP RAISE NOTICE '% % % % % % %', r.command_tag, r.classid::regclass, r.objsubid, r.object_type, r.schema_name, r.object_identity, r.in_extension; END LOOP; END $$",
    "CREATE FUNCTION drops() RETURNS event_trigger LANGUAGE plpgsql AS $$ DECLARE r record; BEGIN FOR r IN SELECT * FROM pg_event_trigger_dropped_objects() WHERE schema_name IS DISTINCT FROM 'pg_toast' LOOP RAISE NOTICE 'drop % % % % % % % % % % %', r.classid::regclass, r.objsubid, r.original, r.normal, r.is_temporary, r.object_type, r.schema_name, r.object_name, regexp_replace(r.object_identity, '_[0-9]+', ''), regexp_replace(r.address_names::text, '_[0-9]+', ''), r.address_args; END LOOP; END $$",
    "CREATE FUNCTION rewrites() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE 'rewrite % %', pg_event_trigger_table_rewrite_oid()::regclass, pg_event_trigger_table_rewrite_reason(); END $$",
    "CREATE EVENT TRIGGER e1 ON ddl_command_end EXECUTE FUNCTION cmds()",
    "CREATE EVENT TRIGGER e2 ON sql_drop EXECUTE FUNCTION drops()",
    "CREATE EVENT TRIGGER e3 ON table_rewrite EXECUTE FUNCTION rewrites()",
];

/// What each command made or changed.
pub(super) const MADE: &[(&str, &[&str])] = &[
    (
        "CREATE TABLE t2 (id serial PRIMARY KEY, b text UNIQUE DEFAULT 'x', c int CHECK (c > 0), d int REFERENCES t2 (id))",
        &[
            "CREATE SEQUENCE pg_class 0 sequence public public.t2_id_seq f",
            "CREATE TABLE pg_class 0 table public public.t2 f",
            "CREATE INDEX pg_class 0 index public public.t2_pkey f",
            "CREATE INDEX pg_class 0 index public public.t2_b_key f",
            "ALTER TABLE pg_class 0 table public public.t2 f",
            "ALTER SEQUENCE pg_class 0 sequence public public.t2_id_seq f",
        ],
    ),
    (
        "CREATE INDEX t2c ON t2 (c)",
        &["CREATE INDEX pg_class 0 index public public.t2c f"],
    ),
    ("CREATE TABLE IF NOT EXISTS t2 (a int)", &[]),
    (
        "CREATE TABLE cta AS SELECT 1 AS a",
        &["CREATE TABLE AS pg_class 0 table public public.cta f"],
    ),
    (
        "SELECT 1 AS a INTO ctb",
        &["SELECT INTO pg_class 0 table public public.ctb f"],
    ),
    (
        "CREATE TEMP TABLE tt (a int)",
        &["CREATE TABLE pg_class 0 table pg_temp pg_temp.tt f"],
    ),
    (
        "CREATE VIEW v1 AS SELECT id FROM t2",
        &["CREATE VIEW pg_class 0 view public public.v1 f"],
    ),
    (
        "CREATE OR REPLACE VIEW v1 AS SELECT id FROM t2",
        &[
            "CREATE VIEW pg_class 0 view public public.v1 f",
            "CREATE VIEW pg_class 0 view public public.v1 f",
        ],
    ),
    (
        "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS a",
        &["CREATE MATERIALIZED VIEW pg_class 0 materialized view public public.mv f"],
    ),
    (
        "REFRESH MATERIALIZED VIEW mv",
        &["REFRESH MATERIALIZED VIEW pg_class 0 materialized view public public.mv f"],
    ),
    (
        "CREATE SCHEMA \"S\"",
        &["CREATE SCHEMA pg_namespace 0 schema <NULL> \"S\" f"],
    ),
    (
        "CREATE SEQUENCE \"S\".q",
        &["CREATE SEQUENCE pg_class 0 sequence S \"S\".q f"],
    ),
    (
        "CREATE TYPE en AS ENUM ('a')",
        &["CREATE TYPE pg_type 0 type public public.en f"],
    ),
    (
        "ALTER TYPE en ADD VALUE 'b'",
        &["ALTER TYPE pg_type 0 type public public.en f"],
    ),
    (
        "CREATE TYPE comp AS (a int, b text)",
        &["CREATE TYPE pg_type 0 type public public.comp f"],
    ),
    (
        "ALTER TYPE comp RENAME ATTRIBUTE a TO aa",
        &["ALTER TYPE pg_class 1 composite type column public public.comp.aa f"],
    ),
    (
        "CREATE DOMAIN dom AS int CONSTRAINT dc CHECK (value > 0)",
        &["CREATE DOMAIN pg_type 0 type public public.dom f"],
    ),
    (
        "ALTER DOMAIN dom RENAME CONSTRAINT dc TO dd",
        &["ALTER DOMAIN pg_constraint 0 domain constraint public dd on public.dom f"],
    ),
    (
        "CREATE FUNCTION f1(int, text) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        &["CREATE FUNCTION pg_proc 0 function public public.f1(integer,pg_catalog.text) f"],
    ),
    (
        "CREATE FUNCTION trf() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN new; END'",
        &["CREATE FUNCTION pg_proc 0 function public public.trf() f"],
    ),
    (
        "CREATE TRIGGER tr1 BEFORE INSERT ON t2 FOR EACH ROW EXECUTE FUNCTION trf()",
        &["CREATE TRIGGER pg_trigger 0 trigger <NULL> tr1 on public.t2 f"],
    ),
    (
        "CREATE POLICY po1 ON t2 USING (true)",
        &["CREATE POLICY pg_policy 0 policy <NULL> po1 on public.t2 f"],
    ),
    (
        "CREATE RULE ru1 AS ON INSERT TO cta DO ALSO SELECT 1",
        &["CREATE RULE pg_rewrite 0 rule <NULL> ru1 on public.cta f"],
    ),
    (
        "CREATE STATISTICS st1 ON id, c FROM t2",
        &["CREATE STATISTICS pg_statistic_ext 0 statistics object public public.st1 f"],
    ),
    (
        "CREATE PUBLICATION pub1",
        &["CREATE PUBLICATION pg_publication 0 publication <NULL> pub1 f"],
    ),
    (
        "ALTER PUBLICATION pub1 ADD TABLE t2",
        &[
            "ALTER PUBLICATION pg_publication_rel 0 publication relation <NULL> public.t2 in publication pub1 f",
        ],
    ),
    (
        "COMMENT ON COLUMN t2.b IS 'x'",
        &["COMMENT pg_class 2 table column public public.t2.b f"],
    ),
    ("COMMENT ON DATABASE postgres IS NULL", &[]),
    (
        "GRANT SELECT ON t2 TO public",
        &["GRANT <NULL> <NULL> TABLE <NULL> <NULL> f"],
    ),
    (
        "ALTER TABLE t2 ADD COLUMN e int",
        &["ALTER TABLE pg_class 0 table public public.t2 f"],
    ),
    (
        "ALTER TABLE t2 RENAME COLUMN e TO f",
        &["ALTER TABLE pg_class 5 table column public public.t2.f f"],
    ),
    (
        "ALTER TABLE t2 RENAME CONSTRAINT t2_c_check TO cc",
        &["ALTER TABLE pg_constraint 0 table constraint public cc on public.t2 f"],
    ),
    (
        "ALTER TABLE t2 ADD COLUMN g bigserial",
        &[
            "rewrite t2 2",
            "CREATE SEQUENCE pg_class 0 sequence public public.t2_g_seq f",
            "ALTER TABLE pg_class 0 table public public.t2 f",
            "ALTER SEQUENCE pg_class 0 sequence public public.t2_g_seq f",
        ],
    ),
    (
        "ALTER INDEX t2c RENAME TO t2d",
        &["ALTER INDEX pg_class 0 index public public.t2d f"],
    ),
    (
        "REINDEX TABLE t2",
        &[
            "REINDEX pg_class 0 index public public.t2_pkey f",
            "REINDEX pg_class 0 index public public.t2_b_key f",
            "REINDEX pg_class 0 index public public.t2d f",
        ],
    ),
    ("TRUNCATE t2", &[]),
    (
        "CREATE TABLE p (a int PRIMARY KEY) PARTITION BY RANGE (a)",
        &[
            "CREATE TABLE pg_class 0 table public public.p f",
            "CREATE INDEX pg_class 0 index public public.p_pkey f",
        ],
    ),
    (
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (1) TO (9)",
        &["CREATE TABLE pg_class 0 table public public.p1 f"],
    ),
];

/// What a command dropped, ahead of what it did, each object followed by
/// what went with it.
pub(super) const DROPPED: &[(&str, &[&str])] = &[
    (
        "CREATE TABLE t1 (a int)",
        &["CREATE TABLE pg_class 0 table public public.t1 f"],
    ),
    (
        "CREATE VIEW v1 AS SELECT * FROM t1",
        &["CREATE VIEW pg_class 0 view public public.v1 f"],
    ),
    (
        "CREATE VIEW v2 AS SELECT * FROM v1",
        &["CREATE VIEW pg_class 0 view public public.v2 f"],
    ),
    (
        "DROP TABLE t1 CASCADE",
        &[
            "drop pg_class 0 t f f table public t1 public.t1 {public,t1} {}",
            "drop pg_type 0 f f f type public t1 public.t1 {public.t1} {}",
            "drop pg_type 0 f f f type public _t1 public.t1[] {public.t1[]} {}",
            "drop pg_class 0 f t f view public v1 public.v1 {public,v1} {}",
            "drop pg_type 0 f f f type public v1 public.v1 {public.v1} {}",
            "drop pg_type 0 f f f type public _v1 public.v1[] {public.v1[]} {}",
            "drop pg_rewrite 0 f t f rule <NULL> <NULL> \"_RETURN\" on public.v1 {public,v1,_RETURN} {}",
            "drop pg_class 0 f t f view public v2 public.v2 {public,v2} {}",
            "drop pg_type 0 f f f type public v2 public.v2 {public.v2} {}",
            "drop pg_type 0 f f f type public _v2 public.v2[] {public.v2[]} {}",
            "drop pg_rewrite 0 f t f rule <NULL> <NULL> \"_RETURN\" on public.v2 {public,v2,_RETURN} {}",
        ],
    ),
    (
        "CREATE TABLE t2 (id serial PRIMARY KEY, b text UNIQUE DEFAULT 'x', c int CHECK (c > 0), d int REFERENCES t2 (id))",
        &[
            "CREATE SEQUENCE pg_class 0 sequence public public.t2_id_seq f",
            "CREATE TABLE pg_class 0 table public public.t2 f",
            "CREATE INDEX pg_class 0 index public public.t2_pkey f",
            "CREATE INDEX pg_class 0 index public public.t2_b_key f",
            "ALTER TABLE pg_class 0 table public public.t2 f",
            "ALTER SEQUENCE pg_class 0 sequence public public.t2_id_seq f",
        ],
    ),
    (
        "CREATE FUNCTION trf() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN new; END'",
        &["CREATE FUNCTION pg_proc 0 function public public.trf() f"],
    ),
    (
        "CREATE TRIGGER tr1 BEFORE INSERT ON t2 FOR EACH ROW EXECUTE FUNCTION trf()",
        &["CREATE TRIGGER pg_trigger 0 trigger <NULL> tr1 on public.t2 f"],
    ),
    (
        "CREATE POLICY po1 ON t2 USING (true)",
        &["CREATE POLICY pg_policy 0 policy <NULL> po1 on public.t2 f"],
    ),
    (
        "DROP TABLE t2",
        &[
            "drop pg_class 0 t f f table public t2 public.t2 {public,t2} {}",
            "drop pg_class 0 f f f sequence public t2_id_seq public.t2_id_seq {public,t2_id_seq} {}",
            "drop pg_type 0 f f f type public t2 public.t2 {public.t2} {}",
            "drop pg_type 0 f f f type public _t2 public.t2[] {public.t2[]} {}",
            "drop pg_attrdef 0 f t f default value public <NULL> for public.t2.id {public,t2,id} {}",
            "drop pg_attrdef 0 f f f default value public <NULL> for public.t2.b {public,t2,b} {}",
            "drop pg_constraint 0 f t f table constraint public <NULL> t2_c_check on public.t2 {public,t2,t2_c_check} {}",
            "drop pg_constraint 0 f f f table constraint public <NULL> t2_id_not_null on public.t2 {public,t2,t2_id_not_null} {}",
            "drop pg_constraint 0 f f f table constraint public <NULL> t2_pkey on public.t2 {public,t2,t2_pkey} {}",
            "drop pg_class 0 f f f index public t2_pkey public.t2_pkey {public,t2_pkey} {}",
            "drop pg_constraint 0 f f f table constraint public <NULL> t2_b_key on public.t2 {public,t2,t2_b_key} {}",
            "drop pg_class 0 f f f index public t2_b_key public.t2_b_key {public,t2_b_key} {}",
            "drop pg_constraint 0 f t f table constraint public <NULL> t2_d_fkey on public.t2 {public,t2,t2_d_fkey} {}",
            "drop pg_trigger 0 f f f trigger public <NULL> \"RI_ConstraintTrigger_a\" on public.t2 {public,t2,RI_ConstraintTrigger_a} {}",
            "drop pg_trigger 0 f f f trigger public <NULL> \"RI_ConstraintTrigger_a\" on public.t2 {public,t2,RI_ConstraintTrigger_a} {}",
            "drop pg_trigger 0 f f f trigger public <NULL> \"RI_ConstraintTrigger_c\" on public.t2 {public,t2,RI_ConstraintTrigger_c} {}",
            "drop pg_trigger 0 f f f trigger public <NULL> \"RI_ConstraintTrigger_c\" on public.t2 {public,t2,RI_ConstraintTrigger_c} {}",
            "drop pg_trigger 0 f f f trigger public <NULL> tr1 on public.t2 {public,t2,tr1} {}",
            "drop pg_policy 0 f f f policy public <NULL> po1 on public.t2 {public,t2,po1} {}",
        ],
    ),
    (
        "DROP FUNCTION trf()",
        &["drop pg_proc 0 t f f function public <NULL> public.trf() {public,trf} {}"],
    ),
    ("DROP TABLE IF EXISTS nosuch", &[]),
    (
        "CREATE TEMP TABLE tt (a int)",
        &["CREATE TABLE pg_class 0 table pg_temp pg_temp.tt f"],
    ),
    (
        "DROP TABLE tt",
        &[
            "drop pg_class 0 t f t table pg_temp tt pg_temp.tt {pg_temp,tt} {}",
            "drop pg_type 0 f f t type pg_temp tt pg_temp.tt {pg_temp.tt} {}",
            "drop pg_type 0 f f t type pg_temp _tt pg_temp.tt[] {pg_temp.tt[]} {}",
        ],
    ),
    (
        "CREATE TYPE comp AS (a int, b text)",
        &["CREATE TYPE pg_type 0 type public public.comp f"],
    ),
    (
        "ALTER TYPE comp DROP ATTRIBUTE b",
        &[
            "drop pg_class 2 t f f composite type column public <NULL> public.comp.b {public,comp,b} {}",
            "ALTER TYPE pg_class 0 composite type public public.comp f",
        ],
    ),
    (
        "DROP TYPE comp",
        &[
            "drop pg_type 0 t f f type public comp public.comp {public.comp} {}",
            "drop pg_class 0 f f f composite type public comp public.comp {public,comp} {}",
            "drop pg_type 0 f f f type public _comp public.comp[] {public.comp[]} {}",
        ],
    ),
    (
        "CREATE DOMAIN dom AS int CHECK (value > 0)",
        &["CREATE DOMAIN pg_type 0 type public public.dom f"],
    ),
    (
        "DROP DOMAIN dom",
        &[
            "drop pg_type 0 t f f type public dom public.dom {public.dom} {}",
            "drop pg_type 0 f f f type public _dom public.dom[] {public.dom[]} {}",
            "drop pg_constraint 0 f f f domain constraint public <NULL> dom_check on public.dom {public.dom} {dom_check}",
        ],
    ),
    (
        "CREATE TABLE t3 (a int NOT NULL, b int DEFAULT 1 UNIQUE, c int DEFAULT 2, CONSTRAINT k1 CHECK (a > 1))",
        &[
            "CREATE TABLE pg_class 0 table public public.t3 f",
            "CREATE INDEX pg_class 0 index public public.t3_b_key f",
        ],
    ),
    (
        "ALTER TABLE t3 DROP COLUMN b, DROP CONSTRAINT k1",
        &[
            "drop pg_constraint 0 t f f table constraint public <NULL> k1 on public.t3 {public,t3,k1} {}",
            "drop pg_class 2 t f f table column public <NULL> public.t3.b {public,t3,b} {}",
            "drop pg_attrdef 0 f f f default value public <NULL> for public.t3.b {public,t3,b} {}",
            "drop pg_constraint 0 f f f table constraint public <NULL> t3_b_key on public.t3 {public,t3,t3_b_key} {}",
            "drop pg_class 0 f f f index public t3_b_key public.t3_b_key {public,t3_b_key} {}",
            "ALTER TABLE pg_class 0 table public public.t3 f",
        ],
    ),
    (
        "ALTER TABLE t3 ALTER c DROP DEFAULT",
        &[
            "drop pg_attrdef 0 t f f default value public <NULL> for public.t3.c {public,t3,c} {}",
            "ALTER TABLE pg_class 0 table public public.t3 f",
        ],
    ),
    (
        "ALTER TABLE t3 ALTER a DROP NOT NULL",
        &[
            "drop pg_constraint 0 t f f table constraint public <NULL> t3_a_not_null on public.t3 {public,t3,t3_a_not_null} {}",
            "ALTER TABLE pg_class 0 table public public.t3 f",
        ],
    ),
    (
        "ALTER TABLE t3 ADD s serial",
        &[
            "rewrite t3 2",
            "CREATE SEQUENCE pg_class 0 sequence public public.t3_s_seq f",
            "ALTER TABLE pg_class 0 table public public.t3 f",
            "ALTER SEQUENCE pg_class 0 sequence public public.t3_s_seq f",
        ],
    ),
    (
        "ALTER TABLE t3 DROP s",
        &[
            "drop pg_class 4 t f f table column public <NULL> public.t3.s {public,t3,s} {}",
            "drop pg_class 0 f f f sequence public t3_s_seq public.t3_s_seq {public,t3_s_seq} {}",
            "drop pg_attrdef 0 f t f default value public <NULL> for public.t3.s {public,t3,s} {}",
            "drop pg_constraint 0 f f f table constraint public <NULL> t3_s_not_null on public.t3 {public,t3,t3_s_not_null} {}",
            "ALTER TABLE pg_class 0 table public public.t3 f",
        ],
    ),
    (
        "CREATE SCHEMA s1",
        &["CREATE SCHEMA pg_namespace 0 schema <NULL> s1 f"],
    ),
    (
        "CREATE TABLE s1.a (x int)",
        &["CREATE TABLE pg_class 0 table s1 s1.a f"],
    ),
    (
        "CREATE FUNCTION s1.fn() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        &["CREATE FUNCTION pg_proc 0 function s1 s1.fn() f"],
    ),
    (
        "DROP SCHEMA s1 CASCADE",
        &[
            "drop pg_namespace 0 t f f schema <NULL> s1 s1 {s1} {}",
            "drop pg_class 0 f t f table s1 a s1.a {s1,a} {}",
            "drop pg_type 0 f f f type s1 a s1.a {s1.a} {}",
            "drop pg_type 0 f f f type s1 _a s1.a[] {s1.a[]} {}",
            "drop pg_proc 0 f t f function s1 <NULL> s1.fn() {s1,fn} {}",
        ],
    ),
];

/// The tables a command writes out again, and why.
pub(super) const REWRITTEN: &[(&str, &[&str])] = &[
    (
        "CREATE TABLE r (a int, b varchar(5), c numeric(5,2), d timestamp(3))",
        &["CREATE TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r ALTER a TYPE bigint",
        &[
            "rewrite r 4",
            "ALTER TABLE pg_class 0 table public public.r f",
        ],
    ),
    (
        "ALTER TABLE r ALTER b TYPE varchar(9)",
        &["ALTER TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r ALTER b TYPE text",
        &["ALTER TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r ALTER b TYPE varchar(3)",
        &[
            "rewrite r 4",
            "ALTER TABLE pg_class 0 table public public.r f",
        ],
    ),
    (
        "ALTER TABLE r ALTER c TYPE numeric(9,2)",
        &["ALTER TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r ALTER c TYPE numeric(9,3)",
        &[
            "rewrite r 4",
            "ALTER TABLE pg_class 0 table public public.r f",
        ],
    ),
    (
        "ALTER TABLE r ALTER d TYPE timestamp",
        &["ALTER TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r ADD COLUMN e int DEFAULT 4",
        &["ALTER TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r ADD COLUMN f timestamptz DEFAULT now()",
        &["ALTER TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r ADD COLUMN g uuid DEFAULT gen_random_uuid()",
        &[
            "rewrite r 2",
            "ALTER TABLE pg_class 0 table public public.r f",
        ],
    ),
    (
        "ALTER TABLE r ADD i timestamptz DEFAULT clock_timestamp()",
        &[
            "rewrite r 2",
            "ALTER TABLE pg_class 0 table public public.r f",
        ],
    ),
    (
        "ALTER TABLE r SET UNLOGGED",
        &[
            "rewrite r 1",
            "ALTER TABLE pg_class 0 table public public.r f",
        ],
    ),
    (
        "ALTER TABLE r SET UNLOGGED",
        &["ALTER TABLE pg_class 0 table public public.r f"],
    ),
    (
        "ALTER TABLE r SET LOGGED, ALTER a TYPE text, ADD COLUMN h serial",
        &[
            "rewrite r 7",
            "ALTER TABLE pg_class 0 table public public.r f",
            "CREATE SEQUENCE pg_class 0 sequence public public.r_h_seq f",
            "ALTER TABLE pg_class 0 table public public.r f",
            "ALTER SEQUENCE pg_class 0 sequence public public.r_h_seq f",
        ],
    ),
    (
        "CREATE TABLE p (a int, b int) PARTITION BY RANGE (a)",
        &["CREATE TABLE pg_class 0 table public public.p f"],
    ),
    (
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (1) TO (5)",
        &["CREATE TABLE pg_class 0 table public public.p1 f"],
    ),
    (
        "CREATE TABLE p2 PARTITION OF p FOR VALUES FROM (5) TO (9)",
        &["CREATE TABLE pg_class 0 table public public.p2 f"],
    ),
    (
        "ALTER TABLE p ALTER b TYPE text",
        &[
            "rewrite p1 4",
            "rewrite p2 4",
            "ALTER TABLE pg_class 0 table public public.p f",
        ],
    ),
];
