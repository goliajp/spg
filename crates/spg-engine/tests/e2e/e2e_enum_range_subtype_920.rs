//! 9.2.0 — a range over an enum orders its bounds as the enum declares its
//! labels, as PostgreSQL 18.6 does. SPG kept such a range's bounds as text
//! and compared them as text, so `mr('sad', 'happy')` over (sad, ok, happy)
//! was refused as misordered, `mr('happy', 'sad')` was taken, containment
//! and ORDER BY followed the alphabet, a bound that is no label was taken,
//! and pg_range named text as the subtype with no operator class, which
//! stopped pg_dump.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer; each group, opened by `/*g*/`,
/// in an engine of its own, as PostgreSQL ran each in its own rolled-back
/// transaction.
const CASES: &str = r#"
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT mr('sad', 'happy')	[sad,happy)
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT mr('happy', 'sad')	ERROR: 22000: range lower bound must be less than or equal to range upper bound
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT '[happy,ok]'::mr	ERROR: 22000: range lower bound must be less than or equal to range upper bound
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT '[sad,xx)'::mr	ERROR: 22P02: invalid input value for enum mood: "xx"
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT mr('sad', 'happy') @> 'ok'::mood, mr('ok', 'happy') @> 'sad'::mood	t|f
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT mr('sad', 'ok') < mr('ok', 'happy'), mr('sad', 'ok', '[]') && mr('ok', 'happy')	t|t
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
CREATE TABLE te (r mr)	
INSERT INTO te VALUES ('[ok,happy)'), ('[sad,happy)'), ('[sad,ok)'), ('empty')	
SELECT string_agg(r::text, ' ' ORDER BY r) FROM te	empty [sad,ok) [sad,happy) [ok,happy)
SELECT r FROM te ORDER BY r	empty\n[sad,ok)\n[sad,happy)\n[ok,happy)
SELECT DISTINCT r FROM te ORDER BY r DESC	[ok,happy)\n[sad,happy)\n[sad,ok)\nempty
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT pg_typeof(lower(mr('sad', 'ok')))	mood
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
SELECT t.typname, g.rngcollation, o.opcname FROM pg_range g JOIN pg_type t ON t.oid = g.rngsubtype JOIN pg_type r ON r.oid = g.rngtypid JOIN pg_opclass o ON o.oid = g.rngsubopc WHERE r.typname = 'mr'	mood|0|enum_ops
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr2 AS RANGE (subtype = mood, collation = "C")	ERROR: 42809: range collation specified but subtype does not support collation
/*g*/ CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')	
CREATE TYPE mr AS RANGE (subtype = mood)	
ALTER TYPE mood ADD VALUE 'meh' BEFORE 'ok'	
SELECT mr('meh', 'ok'), mr('sad', 'meh')	[meh,ok)|[sad,meh)
"#;

#[test]
fn a_range_over_an_enum_orders_its_bounds_as_the_enum_does() {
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
