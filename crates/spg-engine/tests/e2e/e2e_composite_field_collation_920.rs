//! 9.2.0 — the collation a composite type's field declares is kept, as
//! PostgreSQL 18.6 keeps it: `pg_attribute.attcollation`,
//! `information_schema.attributes.collation_name`, ALTER TYPE's ADD
//! ATTRIBUTE and ALTER ATTRIBUTE … TYPE (a new type takes its own unless
//! one is written), and a COLLATE on a type that takes none refused. SPG
//! parsed the clause and dropped it, so every field showed the database's
//! collation and pg_dump wrote the type without it.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer; each group, opened by `/*g*/`,
/// in an engine of its own.
const CASES: &str = r#"
/*g*/ CREATE TYPE c1 AS (x int COLLATE "C")	ERROR: 42804: collations are not supported by type integer
/*g*/ CREATE TYPE c2 AS (x text COLLATE "nope")	ERROR: 42704: collation "nope" for encoding "UTF8" does not exist
/*g*/ CREATE TYPE c3 AS (x text COLLATE "C", y varchar(3) COLLATE "POSIX", z text)	
SELECT string_agg(attname || ':' || attcollation, ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'c3'::regclass AND attnum > 0	x:950,y:951,z:100
/*g*/ CREATE TYPE c3 AS (x text COLLATE "C", y varchar(3) COLLATE "POSIX", z text)	
SELECT string_agg(attribute_name || ':' || coalesce(collation_name, '-'), ',' ORDER BY ordinal_position) FROM information_schema.attributes WHERE udt_name = 'c3'	x:C,y:POSIX,z:-
/*g*/ CREATE TYPE c3 AS (x text COLLATE "C", z text)	
ALTER TYPE c3 ALTER ATTRIBUTE x TYPE varchar(5)	
SELECT string_agg(attname || ':' || attcollation, ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'c3'::regclass AND attnum > 0	x:100,z:100
/*g*/ CREATE TYPE c3 AS (x text, z text)	
ALTER TYPE c3 ALTER ATTRIBUTE x TYPE varchar(5) COLLATE "C"	
SELECT string_agg(attname || ':' || attcollation, ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'c3'::regclass AND attnum > 0	x:950,z:100
/*g*/ CREATE TYPE c3 AS (x text)	
ALTER TYPE c3 ADD ATTRIBUTE w text COLLATE "C"	
SELECT string_agg(attname || ':' || attcollation, ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'c3'::regclass AND attnum > 0	x:100,w:950
/*g*/ CREATE TYPE c3 AS (x text)	
ALTER TYPE c3 ADD ATTRIBUTE v int COLLATE "C"	ERROR: 42804: collations are not supported by type integer
"#;

#[test]
fn a_composite_field_keeps_its_collation() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        if line.starts_with("/*g*/") {
            e = Engine::new();
        }
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
