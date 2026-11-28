//! 9.2.0 — the system tables' and views' columns in `pg_attribute` as
//! PostgreSQL 18.6 describes them: NOT NULL and the collation it gives
//! each, an information_schema domain laid out as its base type, the
//! composite type's fields collated and dimensioned as their types, and `pg_attribute`'s
//! own columns in PostgreSQL 18's order. SPG marked only what its own
//! nullability said, gave `spcoptions` and the like no collation, laid out
//! `cardinal_number` as a varlena, gave no array column a dimension, answered `is_supported` as
//! `character_data`, and kept `attstattarget` fourth, so `SELECT *` from
//! `pg_attribute` lined up with no PostgreSQL client's expectations.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer, as in the system index cases.
const CASES: &str = r#"
SELECT 'columns', count(*), md5(string_agg(row(a.attrelid, a.attname, a.atttypid, a.attlen, a.attnum, a.atttypmod, a.attndims, a.attbyval, a.attalign, a.attstorage, a.attnotnull, a.attcollation)::text, ',' ORDER BY a.attrelid, a.attnum)) FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid WHERE c.relnamespace IN (11, 'information_schema'::regnamespace) AND c.relkind IN ('r', 'v') AND a.attnum > 0 AND a.attrelid <> 2619 AND NOT (a.attrelid = 3429 AND a.attname = 'stxdexpr')	columns|2087|e32455f42eda1157a75d322a7d6c20f2
SELECT string_agg(attname, ' ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'pg_attribute'::regclass AND attnum > 0	attrelid attname atttypid attlen attnum atttypmod attndims attbyval attalign attstorage attcompression attnotnull atthasdef atthasmissing attidentity attgenerated attisdropped attislocal attinhcount attcollation attstattarget attacl attoptions attfdwoptions attmissingval
SELECT attname, atttypid, attlen, attbyval, attalign, attstorage, attcollation FROM pg_attribute WHERE attrelid = 'information_schema.sql_features'::regclass OR (attrelid = 'information_schema.columns'::regclass AND attname IN ('ordinal_position', 'table_name')) OR (attrelid = 'information_schema.triggers'::regclass AND attname = 'created') ORDER BY attrelid, attnum	table_name|13312|64|f|c|p|950\nordinal_position|13307|4|t|i|p|0\ntableoid|26|4|t|i|p|0\ncmax|29|4|t|i|p|0\nxmax|28|4|t|i|p|0\ncmin|29|4|t|i|p|0\nxmin|28|4|t|i|p|0\nctid|27|6|f|s|p|0\nfeature_id|13310|-1|f|i|x|950\nfeature_name|13310|-1|f|i|x|950\nsub_feature_id|13310|-1|f|i|x|950\nsub_feature_name|13310|-1|f|i|x|950\nis_supported|13320|-1|f|i|x|950\nis_verified_by|13310|-1|f|i|x|950\ncomments|13310|-1|f|i|x|950\ncreated|13318|8|t|d|p|0
SELECT attname, attnotnull, attcollation FROM pg_attribute WHERE attrelid = 'pg_tablespace'::regclass AND attnum > 0 ORDER BY attnum	oid|t|0\nspcname|t|950\nspcowner|t|0\nspcacl|f|0\nspcoptions|f|950
CREATE TYPE zc AS (x int, y text, z name)	
SELECT attname, attcollation FROM pg_attribute WHERE attrelid = (SELECT typrelid FROM pg_type WHERE typname = 'zc') ORDER BY attnum	x|0\ny|100\nz|950
CREATE TABLE za (a int NOT NULL DEFAULT 3, b text COLLATE "C", c numeric(5,2), d int)	
ALTER TABLE za DROP COLUMN d	
ALTER TABLE za ALTER COLUMN a SET STATISTICS 50	
SELECT regexp_replace(row_to_json(a)::text, '"attrelid":"[0-9]+",', '') FROM pg_attribute a WHERE attrelid = 'za'::regclass ORDER BY attnum	{"attname":"tableoid","atttypid":"26","attlen":4,"attnum":-6,"atttypmod":-1,"attndims":0,"attbyval":true,"attalign":"i","attstorage":"p","attcompression":"","attnotnull":true,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"cmax","atttypid":"29","attlen":4,"attnum":-5,"atttypmod":-1,"attndims":0,"attbyval":true,"attalign":"i","attstorage":"p","attcompression":"","attnotnull":true,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"xmax","atttypid":"28","attlen":4,"attnum":-4,"atttypmod":-1,"attndims":0,"attbyval":true,"attalign":"i","attstorage":"p","attcompression":"","attnotnull":true,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"cmin","atttypid":"29","attlen":4,"attnum":-3,"atttypmod":-1,"attndims":0,"attbyval":true,"attalign":"i","attstorage":"p","attcompression":"","attnotnull":true,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"xmin","atttypid":"28","attlen":4,"attnum":-2,"atttypmod":-1,"attndims":0,"attbyval":true,"attalign":"i","attstorage":"p","attcompression":"","attnotnull":true,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"ctid","atttypid":"27","attlen":6,"attnum":-1,"atttypmod":-1,"attndims":0,"attbyval":false,"attalign":"s","attstorage":"p","attcompression":"","attnotnull":true,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"a","atttypid":"23","attlen":4,"attnum":1,"atttypmod":-1,"attndims":0,"attbyval":true,"attalign":"i","attstorage":"p","attcompression":"","attnotnull":true,"atthasdef":true,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":50,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"b","atttypid":"25","attlen":-1,"attnum":2,"atttypmod":-1,"attndims":0,"attbyval":false,"attalign":"i","attstorage":"x","attcompression":"","attnotnull":false,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"950","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"c","atttypid":"1700","attlen":-1,"attnum":3,"atttypmod":327686,"attndims":0,"attbyval":false,"attalign":"i","attstorage":"m","attcompression":"","attnotnull":false,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":false,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}\n{"attname":"........pg.dropped.4........","atttypid":"0","attlen":4,"attnum":4,"atttypmod":-1,"attndims":0,"attbyval":true,"attalign":"i","attstorage":"p","attcompression":"","attnotnull":false,"atthasdef":false,"atthasmissing":false,"attidentity":"","attgenerated":"","attisdropped":true,"attislocal":true,"attinhcount":0,"attcollation":"0","attstattarget":null,"attacl":null,"attoptions":null,"attfdwoptions":null,"attmissingval":null}
CREATE TABLE zq (a int[], b text[])	
CREATE VIEW zqv AS SELECT a, b, ARRAY[1] AS c FROM zq	
CREATE TYPE zqc AS (x int[], y bigint[], z text)	
SELECT attrelid::regclass, attname, attndims, attcollation FROM pg_attribute WHERE attrelid IN ('zq'::regclass, 'zqv'::regclass, (SELECT typrelid FROM pg_type WHERE typname = 'zqc')) AND attnum > 0 ORDER BY 1, attnum	zq|a|1|0\nzq|b|1|100\nzqv|a|0|0\nzqv|b|0|100\nzqv|c|0|0\nzqc|x|1|0\nzqc|y|1|0\nzqc|z|0|100
"#;

#[test]
fn the_system_columns_are_described_as_postgresql_describes_them() {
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
