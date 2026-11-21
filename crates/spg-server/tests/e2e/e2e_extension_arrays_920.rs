//! 9.2.0 — arrays of pgvector's `vector` and `halfvec` and of `hstore`.
//!
//! A `vector[]`, `halfvec[]` or `hstore[]` column was refused at CREATE
//! TABLE (`Vector { dim: 0, encoding: F32 }[] not yet supported`) and
//! `'{…}'::vector[]` was a syntax error. Expected values are PostgreSQL
//! 18's with pgvector 0.8.2 and hstore 1.8.

use crate::e2e_drop_column_920::{across_restarts, err, reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use crate::e2e_user_type_wire_920::{binary, described, simple, unhex};

#[test]
fn vector_and_hstore_arrays_store_compare_and_read_back() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE EXTENSION vector",
        "CREATE EXTENSION hstore",
        "CREATE TABLE va (id int, a vector(2)[], b halfvec[], c hstore[])",
        "INSERT INTO va VALUES (1, ARRAY['[1,2]'::vector, NULL], '{\"[1,2]\"}', ARRAY['a=>1'::hstore])",
        "INSERT INTO va (id, a) VALUES (2, '{\"[3,4]\"}')",
    ] {
        ok(&mut s, sql);
    }
    // each element has the column's dimension
    let e = err(
        &mut s,
        "INSERT INTO va (a) VALUES (ARRAY['[1,2,3]'::vector])",
    );
    assert!(e.contains("expected 2 dimensions, not 3"), "{e}");
    let e = err(&mut s, "SELECT '{\"[1,2,3]\"}'::vector(2)[]");
    assert!(e.contains("expected 2 dimensions, not 3"), "{e}");
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT a, b, c FROM va WHERE id = 1",
                vec![r#"{"[1,2]",NULL}|{"[1,2]"}|{"\"a\"=>\"1\""}"#],
            ),
            (
                "SELECT pg_typeof(a), pg_typeof(b), pg_typeof(c), pg_typeof(a[1]), a[1] FROM va WHERE id = 1",
                vec!["vector[]|halfvec[]|hstore[]|vector|[1,2]"],
            ),
            (
                "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
                 WHERE attrelid = 'va'::regclass AND attnum > 1 ORDER BY attnum",
                vec!["vector(2)[]", "halfvec[]", "hstore[]"],
            ),
            (
                "SELECT udt_schema, udt_name FROM information_schema.columns \
                 WHERE table_name = 'va' AND ordinal_position > 1 ORDER BY ordinal_position",
                vec!["public|_vector", "public|_halfvec", "public|_hstore"],
            ),
            (
                "SELECT t.typname, t.typelem = 'vector'::regtype FROM pg_attribute a \
                 JOIN pg_type t ON t.oid = a.atttypid WHERE attrelid = 'va'::regclass AND attname = 'a'",
                vec!["_vector|t"],
            ),
        ] {
            assert_eq!(ok(s, sql), want, "{sql}");
        }
    });
    let mut s = reconnect(&dir);
    for (sql, want) in [
        (
            "SELECT pg_typeof(array_agg(a[1])), pg_typeof(ARRAY['[1]'::vector]) FROM va",
            vec!["vector[]|vector[]"],
        ),
        // element by element, each by its type's order, a NULL last
        (
            "SELECT '{\"[1,2]\"}'::vector[] = '{\"[1,2]\"}'::vector[], \
             '{\"[1,2,0]\"}'::vector[] < '{\"[1,3]\"}'::vector[], \
             '{\"[2]\"}'::vector[] < '{\"[1,3]\"}'::vector[], \
             '{\"[1,2]\",NULL}'::vector[] > '{\"[1,2]\",\"[9,9]\"}'::vector[]",
            vec!["t|t|f|t"],
        ),
        (
            "SELECT '{\"a=>1\"}'::hstore[] < '{\"a=>2\"}'::hstore[], \
             '{\"b=>1\"}'::hstore[] < '{\"a=>1,c=>2\"}'::hstore[], \
             '{a}'::name[] = '{a}'::name[], '{0}'::varbit[] < '{1}'::varbit[]",
            vec!["t|f|t|t"],
        ),
        ("SELECT id FROM va ORDER BY a DESC", vec!["2", "1"]),
        (
            "SELECT 'vector(3)[]'::regtype, 'halfvec[]'::regtype, \
             'public.vector[]'::regtype = '_vector'::regtype, 'vector(3)'::regtype",
            vec!["vector[]|halfvec[]|t|vector"],
        ),
        (
            "SELECT '{\"[1,2]\"}'::vector(2)[], pg_typeof('{\"[1]\"}'::halfvec(1)[])",
            vec![r#"{"[1,2]"}|halfvec[]"#],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }

    // a default casting to the array names the extension's schema where the
    // path does not reach it, as pg_dump reads it
    ok(
        &mut s,
        "CREATE TABLE vd (d vector[] DEFAULT '{}'::vector[])",
    );
    ok(&mut s, "SET search_path = ''");
    assert_eq!(
        ok(
            &mut s,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'public.vd'::regclass"
        ),
        ["'{}'::public.vector[]"]
    );
    ok(&mut s, "RESET search_path");

    // in the binary format each element is in its type's own send form
    let vector = ok(&mut s, "SELECT 'vector'::regtype::oid")[0]
        .parse::<u32>()
        .unwrap();
    let mut want = unhex("000000010000000100000000");
    want[8..12].copy_from_slice(&vector.to_be_bytes());
    want.extend(unhex(
        "00000002000000010000000c000200003f80000040000000ffffffff",
    ));
    assert_eq!(
        binary(&mut s, "SELECT a FROM va WHERE id = 1"),
        [[Some(want)]]
    );
    // and a client is told the array type an aggregate builds
    let array = ok(&mut s, "SELECT '_vector'::regtype::oid")[0]
        .parse::<u32>()
        .unwrap();
    assert_eq!(
        simple(&mut s, "SELECT array_agg(a[1]), a FROM va GROUP BY a").0,
        [array, array]
    );
    assert_eq!(described(&mut s, "SELECT array_agg(a[1]) FROM va"), [array]);
    // a SELECT is planned with the operator `OPERATOR(public.<->)` names,
    // so its result is described as that operator's
    assert_eq!(
        simple(
            &mut s,
            "SELECT a[1] OPERATOR(public.<->) a[1] FROM va WHERE id = 1"
        )
        .0,
        [701]
    );
    assert_eq!(
        simple(
            &mut s,
            "UPDATE va SET id = id WHERE id = 1 RETURNING a[1] OPERATOR(public.<->) a[1]"
        )
        .0,
        [701]
    );
    assert_eq!(
        simple(
            &mut s,
            "DELETE FROM va WHERE id = 9 RETURNING a[1] OPERATOR(public.<->) a[1]"
        )
        .0,
        [701]
    );

    // an array column depends on the type, listed ahead of its columns
    ok(&mut s, "CREATE TABLE vk (c2 hstore[], k hstore, k2 hstore)");
    let (_, detail) = err_detail(&mut s, "DROP EXTENSION hstore");
    assert_eq!(
        detail,
        "column c of table va depends on type hstore[]\n\
         column c2 of table vk depends on type hstore[]\n\
         column k2 of table vk depends on type hstore\n\
         column k of table vk depends on type hstore"
    );
    ok(&mut s, "DROP EXTENSION hstore CASCADE");
    assert_eq!(
        ok(
            &mut s,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'va'::regclass AND attnum = 4"
        ),
        ["-"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
