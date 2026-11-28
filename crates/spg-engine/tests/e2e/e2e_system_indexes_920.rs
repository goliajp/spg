//! 9.2.0 — PostgreSQL 18.6's own indexes, TOAST relations and catalog
//! constraints in the catalogs: pg_catalog's 124 indexes and pg_toast's 39
//! tables and 39 indexes in `pg_class`, `pg_index`, `pg_attribute` and
//! `pg_indexes`, each catalog's TOAST table in `reltoastrelid`, the 192
//! constraints on pg_catalog's tables in `pg_constraint`, and the rows of
//! `pg_depend` naming them; `pg_get_indexdef` and `pg_get_constraintdef`
//! print them, and regclass reads and writes their names. None of this
//! was there, so `\d pg_tablespace` listed no index. The answers are
//! PostgreSQL's.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer: its rows, columns joined by `|`
/// and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
SELECT 'class', count(*), md5(string_agg(row(oid, relname, relnamespace, reltype, reloftype, relam, relfilenode, reltablespace, reltoastrelid, relhasindex, relisshared, relpersistence, relkind, relnatts, relchecks, relhasrules, relhastriggers, relhassubclass, relrowsecurity, relforcerowsecurity, relispopulated, relreplident, relispartition, reloptions)::text, ',' ORDER BY oid)) FROM pg_class WHERE relnamespace IN (11, 99) AND relkind IN ('i', 't')	class|202|0b41beef694761d73fefc93513dcb7a5
SELECT 'index', count(*), md5(string_agg(row(indexrelid, indrelid, indnatts, indnkeyatts, indisunique, indnullsnotdistinct, indisprimary, indisexclusion, indimmediate, indisclustered, indisvalid, indcheckxmin, indisready, indislive, indisreplident, indkey, indcollation, indclass, indoption, indexprs, indpred)::text, ',' ORDER BY indexrelid)) FROM pg_index WHERE indexrelid < 16384	index|163|df532559dbf7414aac81b303e8870959
SELECT 'attribute', count(*), md5(string_agg(row(attrelid, attname, atttypid, attlen, attnum, atttypmod, attndims, attbyval, attalign, attstorage, attcompression, attnotnull, atthasdef, attisdropped, attislocal, attinhcount, attcollation)::text, ',' ORDER BY attrelid, attnum)) FROM pg_attribute WHERE attrelid IN (SELECT oid FROM pg_class WHERE relnamespace IN (11, 99) AND relkind IN ('i', 't'))	attribute|634|6f570570d185ff874d4c4027c12b5c0f
SELECT 'constraint', count(*), md5(string_agg(row(oid, conname, connamespace, contype, condeferrable, condeferred, convalidated, conrelid, contypid, conindid, conparentid, confrelid, conislocal, coninhcount, connoinherit, conkey)::text, ',' ORDER BY oid)) FROM pg_constraint WHERE connamespace = 11	constraint|192|a82e59d3363eceb5b5c3a0e35076b207
SELECT 'depend', count(*), md5(string_agg(row(classid, objid, objsubid, refclassid, refobjid, refobjsubid, deptype)::text, ',' ORDER BY classid, objid, objsubid, refclassid, refobjid, refobjsubid)) FROM pg_depend WHERE objid IN (SELECT oid FROM pg_class WHERE relnamespace IN (11, 99) AND relkind IN ('i', 't')) OR refobjid IN (SELECT oid FROM pg_class WHERE relnamespace IN (11, 99) AND relkind IN ('i', 't'))	depend|12|11adf91044d2415b2901fd54502cebfb
SELECT 'indexes', count(*), md5(string_agg(row(schemaname, tablename, indexname, tablespace, indexdef)::text, ',' ORDER BY indexname)) FROM pg_indexes WHERE schemaname = 'pg_catalog'	indexes|124|cc0ce4a1fc10f494d0efd5f0670a0c1f
SELECT 'defs', md5(string_agg(pg_get_indexdef(indexrelid) || pg_get_indexdef(indexrelid, 0, true), ',' ORDER BY indexrelid)) FROM pg_index WHERE indexrelid < 16384	defs|1173f206339f70aa31efeb680d056a02
SELECT 'cdefs', md5(string_agg(pg_get_constraintdef(oid) || pg_get_constraintdef(oid, true), ',' ORDER BY oid)) FROM pg_constraint WHERE connamespace = 11	cdefs|3da5183ef544ae8ee8d31abcbeffc111
SELECT 'toast', count(*), md5(string_agg(row(relname, reltoastrelid)::text, ',' ORDER BY oid)) FROM pg_class WHERE relnamespace = 11 AND relkind = 'r'	toast|64|c293d3053bdf7a762ec34ef6481826b3
SELECT 'cols', md5(string_agg(pg_get_indexdef(indexrelid, k, true) || '/' || pg_get_indexdef(indexrelid, k, false), ',' ORDER BY indexrelid, k)) FROM pg_index, generate_series(0, 4) k WHERE indexrelid < 16384	cols|6672c76db75f82bb6ebf17d7002d57f5
SELECT 'one', md5(string_agg(pg_get_indexdef(indexrelid), ',' ORDER BY indexrelid)) FROM pg_index WHERE indexrelid < 16384	one|0cb219d750a90f6a5fcb59941a58f792
SELECT pg_get_indexdef('pg_tablespace_oid_index'::regclass, 0, true), pg_get_indexdef(2697, 1, true), pg_get_indexdef(2697, 2, true) = ''	CREATE UNIQUE INDEX pg_tablespace_oid_index ON pg_tablespace USING btree (oid)|oid|t
SELECT conname, contype, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'pg_tablespace'::regclass ORDER BY oid	pg_tablespace_oid_not_null|n|NOT NULL oid\npg_tablespace_oid_index|p|PRIMARY KEY (oid)\npg_tablespace_spcname_index|u|UNIQUE (spcname)
SELECT c2.relname, i.indisprimary, i.indisunique, i.indisvalid, pg_get_constraintdef(con.oid, true), c2.reltablespace FROM pg_class c, pg_class c2, pg_index i LEFT JOIN pg_constraint con ON (conrelid = i.indrelid AND conindid = i.indexrelid AND contype IN ('p', 'u', 'x')) WHERE c.oid = 'pg_toast.pg_toast_1262'::regclass AND c.oid = i.indrelid AND i.indexrelid = c2.oid ORDER BY i.indisprimary DESC, c2.relname	pg_toast_1262_index|t|t|t||1664
SELECT md5(string_agg(oid::regclass::text, ',' ORDER BY oid)) FROM pg_class WHERE relnamespace IN (11, 99) AND relkind IN ('i', 't')	a6e0084ac52eaad706bbe459087b00b7
SELECT 'pg_catalog.pg_class_oid_index'::regclass::oid, 'pg_toast.pg_toast_1262'::regclass::oid	2662|4177
"#;

pub(crate) fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        // a value of several lines, as rows are
                        v => spg_engine::eval::value_to_text(v).replace('\n', "\\n"),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let primary = spg_engine::sqlstate::without_table_suffix(&code, primary);
            let primary = primary.strip_prefix("parse: ").unwrap_or(primary);
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn the_system_indexes_and_constraints_are_catalogued() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
