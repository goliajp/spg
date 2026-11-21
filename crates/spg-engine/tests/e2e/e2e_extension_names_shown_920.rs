//! 9.2.0 — what pgvector and hstore bring, named in a definition as
//! PostgreSQL 18.6 names it: with the extension's schema where the search
//! path does not reach it (pg_dump's empty path), an operator as
//! `OPERATOR(public.<->)`, and a string constant beside one of their values
//! typed as PostgreSQL resolves it (`'a'::text` for hstore's `->`).
//!
//! SPG wrote them bare (`l2_normalize('[3,4]'::vector)`, `c -> 'a'`), so a
//! dump of a database using them in a default, a CHECK, an index or a view
//! did not restore; and `c || 'b=>2'` came out as `c || 'b=>2'::text`, an
//! operator hstore does not have. Expected values are PostgreSQL 18.4's with
//! pgvector 0.8.2 and hstore 1.8.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const SETUP: [&str; 6] = [
    r#"CREATE EXTENSION vector"#,
    r#"CREATE EXTENSION hstore"#,
    r#"CREATE TABLE q5 (a vector, c hstore, e vector(2) DEFAULT l2_normalize('[3,4]'::vector), n int DEFAULT vector_dims('[1]'::vector), b halfvec[] DEFAULT '{"[1,2]"}', CHECK (c ? 'a'))"#,
    r#"CREATE INDEX q5_e ON q5 ((e <-> '[1,1]'::vector))"#,
    r#"CREATE INDEX q5_c ON q5 (n) WHERE c ? 'a'"#,
    r#"CREATE VIEW v9 AS SELECT c -> 'a' x1, c ? 'a' x2, c ?| '{a}' x4, c @> 'a=>1' x5, c || 'b=>2' x6, a <-> '[1]' x7, a = '[1]' x8, a + '[1]' x9, vector_dims(a) x10, '[1]'::vector x11, '[1]'::halfvec(1) x12 FROM q5"#,
];

const SHOWN: [&str; 4] = [
    r#"SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'public.q5'::regclass ORDER BY adnum"#,
    r#"SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'public.q5'::regclass"#,
    r#"SELECT pg_get_indexdef(indexrelid) FROM pg_index WHERE indrelid = 'public.q5'::regclass ORDER BY 1"#,
    r#"SELECT pg_get_viewdef('public.v9')"#,
];

#[test]
fn an_extensions_objects_are_named_as_the_path_needs() {
    let mut e = Engine::new();
    for sql in SETUP {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (path, want) in [
        ("SET search_path = ''", EMPTY),
        ("SET search_path = public", ON_PATH),
    ] {
        run(&mut e, path);
        for (sql, want) in SHOWN.iter().zip(want) {
            assert_eq!(run(&mut e, sql), want, "{path}: {sql}");
        }
    }
}

const EMPTY: [&str; 4] = [
    r#"public.l2_normalize('[3,4]'::public.vector)
public.vector_dims('[1]'::public.vector)
'{"[1,2]"}'::public.halfvec[]"#,
    r#"CHECK ((c OPERATOR(public.?) 'a'::text))"#,
    r#"CREATE INDEX q5_c ON public.q5 USING btree (n) WHERE (c OPERATOR(public.?) 'a'::text)
CREATE INDEX q5_e ON public.q5 USING btree (((e OPERATOR(public.<->) '[1,1]'::public.vector)))"#,
    r#" SELECT (c OPERATOR(public.->) 'a'::text) AS x1,
    (c OPERATOR(public.?) 'a'::text) AS x2,
    (c OPERATOR(public.?|) '{a}'::text[]) AS x4,
    (c OPERATOR(public.@>) '"a"=>"1"'::public.hstore) AS x5,
    (c OPERATOR(public.||) '"b"=>"2"'::public.hstore) AS x6,
    (a OPERATOR(public.<->) '[1]'::public.vector) AS x7,
    (a OPERATOR(public.=) '[1]'::public.vector) AS x8,
    (a OPERATOR(public.+) '[1]'::public.vector) AS x9,
    public.vector_dims(a) AS x10,
    '[1]'::public.vector AS x11,
    '[1]'::public.halfvec(1) AS x12
   FROM public.q5;"#,
];

const ON_PATH: [&str; 4] = [
    r#"l2_normalize('[3,4]'::vector)
vector_dims('[1]'::vector)
'{"[1,2]"}'::halfvec[]"#,
    r#"CHECK ((c ? 'a'::text))"#,
    r#"CREATE INDEX q5_c ON public.q5 USING btree (n) WHERE (c ? 'a'::text)
CREATE INDEX q5_e ON public.q5 USING btree (((e <-> '[1,1]'::vector)))"#,
    r#" SELECT (c -> 'a'::text) AS x1,
    (c ? 'a'::text) AS x2,
    (c ?| '{a}'::text[]) AS x4,
    (c @> '"a"=>"1"'::hstore) AS x5,
    (c || '"b"=>"2"'::hstore) AS x6,
    (a <-> '[1]'::vector) AS x7,
    (a = '[1]'::vector) AS x8,
    (a + '[1]'::vector) AS x9,
    vector_dims(a) AS x10,
    '[1]'::vector AS x11,
    '[1]'::halfvec(1) AS x12
   FROM q5;"#,
];

/// A generated column's and a policy's operator, which `pg_get_expr` types
/// by the relation it is given. Their constants are not yet spelt as
/// PostgreSQL's (`('[0,0]')::public.vector` against `'[0,0]'::public.vector`,
/// `'a'` against `'a'::text`), which the restore reads the same either way.
#[test]
fn an_extensions_operator_is_named_in_pg_get_expr() {
    let mut e = Engine::new();
    for sql in [
        "CREATE EXTENSION vector",
        "CREATE EXTENSION hstore",
        "CREATE TABLE q6 (e vector(2), c hstore, \
         g float8 GENERATED ALWAYS AS (e <-> '[0,0]'::vector) STORED)",
        "CREATE POLICY qp ON q6 USING (c ? 'a')",
        "SET search_path = ''",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, op) in [
        (
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'public.q6'::regclass",
            "e OPERATOR(public.<->) ",
        ),
        (
            "SELECT pg_get_expr(polqual, polrelid) FROM pg_policy WHERE polname = 'qp'",
            "c OPERATOR(public.?) ",
        ),
    ] {
        let got = run(&mut e, sql);
        assert!(got.starts_with(&format!("({op}")), "{sql}: {got}");
    }
}
