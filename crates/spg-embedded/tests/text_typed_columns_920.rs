//! 9.2.0 — jsonpath, refcursor, pg_snapshot and txid_snapshot are column
//! types, as on PostgreSQL 18.6; CREATE TABLE refused each, "type ... does
//! not exist". Expected values are PostgreSQL 18.6's.

#[path = "common/mod.rs"]
mod common;

use spg_embedded::Database;
use spg_storage::Value;

fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_text_typed_column_keeps_its_type_and_its_input_rules() {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-text-typed-columns-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.spgdb");
    {
        let mut db = Database::open_path(&path).unwrap();
        for sql in [
            "CREATE TABLE vt (k int, j jsonpath, r refcursor, s pg_snapshot, x txid_snapshot)",
            "INSERT INTO vt VALUES (1, '$.a', 'c1', '10:20:12,15', '10:20:'), \
             (2, '$.b[*] ? (@ > 1)', 'C2', '5:5:', '7:9:8')",
            "INSERT INTO vt (k, s, x) VALUES (3, '010:20:12,12,', ' +1:5:')",
            "CHECKPOINT",
        ] {
            db.execute(sql).unwrap();
        }
    }
    let mut db = Database::open_path(&path).unwrap();
    for (sql, want) in [
        (
            "SELECT string_agg(concat_ws('/', j, r, s, x), ' ' ORDER BY k) FROM vt",
            "$.\"a\"/c1/10:20:12,15/10:20: $.\"b\"[*]?(@ > 1)/C2/5:5:/7:9:8 10:20:12/1:5:",
        ),
        (
            "SELECT string_agg(jsonb_path_query_array('{\"a\":1,\"b\":[1,2,3]}', j)::text, ' ' \
             ORDER BY k) FROM vt",
            "[1] [2, 3]",
        ),
        (
            "SELECT string_agg(attname || ' ' || atttypid || ' ' || format_type(atttypid, atttypmod), \
             ', ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'vt'::regclass AND attnum > 1",
            "j 4072 jsonpath, r 1790 refcursor, s 5038 pg_snapshot, x 2970 txid_snapshot",
        ),
        (
            "SELECT string_agg(udt_name || ':' || data_type, ', ' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'vt' AND ordinal_position > 1",
            "jsonpath:jsonpath, refcursor:refcursor, pg_snapshot:pg_snapshot, \
             txid_snapshot:txid_snapshot",
        ),
        (
            "SELECT concat_ws(' ', pg_typeof(j), pg_typeof(r), pg_typeof(s), pg_typeof(x)) \
             FROM vt WHERE k = 1",
            "jsonpath refcursor pg_snapshot txid_snapshot",
        ),
    ] {
        assert_eq!(text(&mut db, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "INSERT INTO vt (k, j) VALUES (4, 'x'::text)",
            "column \"j\" is of type jsonpath but expression is of type text",
        ),
        (
            "INSERT INTO vt (k, r) VALUES (4, 5)",
            "column \"r\" is of type refcursor but expression is of type integer",
        ),
        (
            "INSERT INTO vt (k, s) VALUES (4, '20:10:')",
            "invalid input syntax for type pg_snapshot: \"20:10:\"",
        ),
        (
            "INSERT INTO vt (k, x) VALUES (4, '10:20:5')",
            "invalid input syntax for type pg_snapshot: \"10:20:5\"",
        ),
    ] {
        let err = db.execute(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
}

/// A built-in the parser has no column spelling for is resolved after the
/// column's DEFAULT was deparsed, which read `'$.x'::text` in pg_attrdef and
/// in a dump. Expected values are PostgreSQL 18.6's.
#[test]
fn a_default_names_the_type_of_its_column() {
    let mut db = Database::open_in_memory();
    db.execute(
        "CREATE TABLE dflt (k int, l pg_lsn DEFAULT '0/10', t tid DEFAULT '(0,1)', \
         j jsonpath DEFAULT '$.x', s pg_snapshot DEFAULT '010:20:', \
         o oidvector DEFAULT '23 25', c cid DEFAULT '5', r refcursor DEFAULT 'it''s')",
    )
    .unwrap();
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(a.attname || '=' || pg_get_expr(d.adbin, d.adrelid), ', ' \
             ORDER BY a.attnum) FROM pg_attrdef d JOIN pg_attribute a \
             ON a.attrelid = d.adrelid AND a.attnum = d.adnum WHERE d.adrelid = 'dflt'::regclass"
        ),
        "l='0/10'::pg_lsn, t='(0,1)'::tid, j='$.\"x\"'::jsonpath, s='10:20:'::pg_snapshot, \
         o='23 25'::oidvector, c='5'::cid, r='it''s'::refcursor"
    );
}

/// The statistics and index internals are column types too, as on
/// PostgreSQL 18.6, but take no value; aclitem takes one. Expected values
/// are PostgreSQL 18.6's.
#[test]
fn an_internal_type_is_a_column_that_holds_only_null() {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-internal-columns-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.spgdb");
    {
        let mut db = Database::open_path(&path).unwrap();
        for sql in [
            "CREATE TABLE it (k int, a aclitem, g gtsvector, n pg_node_tree, d pg_ndistinct, \
             p pg_dependencies, m pg_mcv_list, b pg_brin_bloom_summary, \
             mm pg_brin_minmax_multi_summary)",
            "INSERT INTO it (k) VALUES (1)",
            "INSERT INTO it (k, a) VALUES (2, 'bench=wr*/bench')",
            "CHECKPOINT",
        ] {
            db.execute(sql).unwrap();
        }
    }
    let mut db = Database::open_path(&path).unwrap();
    for (sql, want) in [
        (
            "SELECT (a = a)::text || ' ' || a::text FROM it WHERE k = 2",
            "true bench=r*w/bench",
        ),
        (
            "SELECT concat_ws(' ', pg_typeof(a), pg_typeof(g), pg_typeof(n), pg_typeof(d), \
             pg_typeof(mm)) FROM it WHERE k = 1",
            "aclitem gtsvector pg_node_tree pg_ndistinct pg_brin_minmax_multi_summary",
        ),
        (
            "SELECT string_agg(attname || ' ' || atttypid || ' ' || format_type(atttypid, atttypmod), \
             ', ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'it'::regclass AND attnum > 1",
            "a 1033 aclitem, g 3642 gtsvector, n 194 pg_node_tree, d 3361 pg_ndistinct, \
             p 3402 pg_dependencies, m 5017 pg_mcv_list, b 4600 pg_brin_bloom_summary, \
             mm 4601 pg_brin_minmax_multi_summary",
        ),
        (
            "SELECT string_agg(udt_name, ', ' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'it' AND ordinal_position > 1",
            "aclitem, gtsvector, pg_node_tree, pg_ndistinct, pg_dependencies, pg_mcv_list, \
             pg_brin_bloom_summary, pg_brin_minmax_multi_summary",
        ),
    ] {
        assert_eq!(text(&mut db, sql), want, "{sql}");
    }
    for (col, shown) in [
        ("g", "gtsvector"),
        ("n", "pg_node_tree"),
        ("d", "pg_ndistinct"),
        ("p", "pg_dependencies"),
        ("m", "pg_mcv_list"),
        ("b", "pg_brin_bloom_summary"),
        ("mm", "brin_minmax_multi_summary"),
    ] {
        let sql = format!("INSERT INTO it (k, {col}) VALUES (3, 'x')");
        let err = db.execute(&sql).unwrap_err().to_string();
        let want = format!("cannot accept a value of type {shown}");
        assert!(err.contains(&want), "{sql}: {err}");
    }
    let err = db
        .execute("INSERT INTO it (k, a) VALUES (3, 'x'::text)")
        .unwrap_err()
        .to_string();
    let want = "column \"a\" is of type aclitem but expression is of type text";
    assert!(err.contains(want), "{err}");
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(castsource::text || '>' || casttarget::text || ':' \
             || castcontext::text || castmethod::text, ' ' ORDER BY castsource, casttarget) \
             FROM pg_cast WHERE castsource IN (194, 1033, 3361, 3402, 3642, 4600, 4601, 5017)"
        ),
        "194>25:ib 3361>17:ib 3361>25:ii 3402>17:ib 3402>25:ii 5017>17:ib 5017>25:ii"
    );
}

/// PostgreSQL 18.6 has no comparison, ordering or grouping for these kinds,
/// but `=` (and so grouping) for aclitem; SPG compared their text.
#[test]
fn a_text_typed_kind_has_only_the_operators_postgresql_gives_it() {
    let mut db = Database::open_in_memory();
    db.execute(
        "CREATE TABLE ot (j jsonpath, r refcursor, s pg_snapshot, x txid_snapshot, a aclitem)",
    )
    .unwrap();
    for (sql, want) in [
        (
            "SELECT 1 FROM ot WHERE j = j",
            "operator does not exist: jsonpath = jsonpath",
        ),
        (
            "SELECT 1 FROM ot WHERE r = 'x'",
            "operator does not exist: refcursor = unknown",
        ),
        (
            "SELECT 1 FROM ot WHERE a <> a",
            "operator does not exist: aclitem <> aclitem",
        ),
        (
            "SELECT 1 FROM ot WHERE x < x",
            "operator does not exist: txid_snapshot < txid_snapshot",
        ),
        (
            "SELECT 1 FROM ot WHERE r IS DISTINCT FROM r",
            "operator does not exist: refcursor = refcursor",
        ),
        (
            "SELECT 1 FROM ot ORDER BY j",
            "could not identify an ordering operator for type jsonpath",
        ),
        (
            "SELECT 1 FROM ot ORDER BY a",
            "could not identify an ordering operator for type aclitem",
        ),
        (
            "SELECT 1 FROM ot GROUP BY j",
            "could not identify an equality operator for type jsonpath",
        ),
        (
            "SELECT DISTINCT s FROM ot",
            "could not identify an equality operator for type pg_snapshot",
        ),
        (
            "SELECT 1 FROM ot WHERE j IN ('$.a')",
            "operator does not exist: jsonpath = unknown",
        ),
        (
            "SELECT 1 FROM ot WHERE a NOT IN (a)",
            "operator does not exist: aclitem <> aclitem",
        ),
        (
            "SELECT j FROM ot UNION SELECT j FROM ot",
            "could not identify an equality operator for type jsonpath",
        ),
        (
            "SELECT j FROM ot INTERSECT ALL SELECT j FROM ot",
            "could not identify an equality operator for type jsonpath",
        ),
        (
            "SELECT j FROM ot ORDER BY 1",
            "could not identify an ordering operator for type jsonpath",
        ),
        (
            "SELECT j AS z FROM ot ORDER BY z",
            "could not identify an ordering operator for type jsonpath",
        ),
    ] {
        let err = db.execute(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
    for sql in [
        "SELECT 1 FROM ot WHERE a = a",
        "SELECT 1 FROM ot WHERE a = 'bench=r/bench'",
        "SELECT 1 FROM ot GROUP BY a",
        "SELECT DISTINCT a FROM ot",
        "SELECT 1 FROM ot WHERE a IN (a)",
        "SELECT j FROM ot UNION ALL SELECT j FROM ot",
    ] {
        db.execute(sql).unwrap();
    }
}

/// A text-typed kind's name resolves to its oid as a regtype: pg_typeof of
/// a jsonpath cast to oid failed, "invalid input syntax for type oid".
/// A composite's pg_typeof is its row type. Expected values are
/// PostgreSQL 18.6's.
#[test]
fn a_text_typed_kind_is_a_regtype() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TYPE t33 AS (a int)").unwrap();
    assert_eq!(
        text(
            &mut db,
            "SELECT concat_ws(' ', pg_typeof('$.a'::jsonpath)::oid, 'jsonpath'::regtype::oid, \
             'pg_snapshot'::regtype::oid, 'aclitem'::regtype::oid, 'refcursor'::regtype, \
             format_type(4072, -1))"
        ),
        "4072 4072 5038 1033 refcursor jsonpath"
    );
    assert_eq!(
        text(
            &mut db,
            "SELECT (pg_typeof(row(1)::t33)::oid = 't33'::regtype::oid)::text"
        ),
        "true"
    );
}
