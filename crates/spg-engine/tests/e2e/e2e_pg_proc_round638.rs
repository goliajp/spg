//! v7.39 (round 638, F20) — pg_proc listed 90 of the functions the engine
//! has.
//!
//! PG has 3415 rows. SPG had 90, so a tool asking "does this function
//! exist" was told no for almost everything the engine can actually do.
//! It has 373 now, 338 distinct names.
//!
//! Every row is measured, not declared. Rounds 636 and 637 probed the
//! dispatcher's 1148 names against the engine; the arity comes out of its
//! own "takes N arg" errors and the return type from
//! `pg_typeof(f(NULL...))`, with typed NULLs where an untyped one left the
//! answer unknown. Only the 283 whose return type could actually be
//! measured were added — the rest are stubs whose result is an untyped
//! NULL, and giving them a made-up type would invent the very thing this
//! catalog exists to report.
//!
//! `pronargs` comes from PG where PG has the function: that is the
//! signature the implementation targets, and SPG's stubs accept any arity,
//! so its own arity probe is not evidence of the intended one. For the 86
//! functions PG does not have, the measured arity is all there is.
//!
//! And the canonical join found the next gap again, as it did for pg_cast
//! last round: 18 of the 373 rows pointed at types pg_type never listed.
//! Four of those orphans predate this round — `array_agg`, `lag`, `lead`,
//! `first_value` and `last_value` have always returned anyelement or
//! anyarray, and neither type was there. Ten types added, read off PG18.

use spg_engine::{Engine, QueryResult};

fn vals(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn round638_pg_proc_lists_what_the_engine_has() {
    let mut e = Engine::new();
    // v7.40.0 — 881 became 882: `isnull`, MySQL's one-argument NULL
    // test, joined the catalog. The count is checked because the
    // catalog is hand-kept and a function that exists but is not listed
    // is invisible to every tool that reads it.
    // v7.39 (round 653) — 373/338 became 716/573. The old numbers were not
    // wrong when written; they were the size of a catalog that listed 338 of
    // the 709 functions the engine answers. The gap was measured by calling
    // every candidate name and reading the engine's own reply, which
    // separates "does not exist" from "takes N args".
    // 9.0.0 — 1115 became 1108. Nineteen rows joined (pg_trgm's fifteen
    // and uuid-ossp's four generators that were implemented and unlisted)
    // and twenty-six left: every function an EXTENSION supplies is in the
    // catalog only once the extension is installed, which is PG 18.6's
    // answer and is what this engine — which has created none — now says.
    // 9.0.0 (S1) — 1108 to 1110: the three-argument `lag` and `lead`,
    // which the engine answers and the catalog had left out.
    // 9.2.0 — 1110 to 1194: the 84 functions the built-in encoding
    // conversions name; then 1343, the 149 functions the built-in types
    // name in `pg_type` once every built-in type is listed; then 1344,
    // `age(xid)`, which the engine answered and the catalog left out; then
    // 1390, the 46 selectivity estimators an operator's RESTRICT / JOIN name;
    // then 1441, the 51 functions the built-in aggregates are made of; then
    // 1447, the four `pg_control_*` functions, `pg_hba_file_rules` and
    // `pg_config`; then 1453, `has_parameter_privilege`'s and
    // `has_largeobject_privilege`'s three overloads each; then 1528, the 75
    // set-returning built-ins the engine runs; then 1557, the 17
    // large-object functions libpq calls by number; then 1558, unique_key_recheck; then 1522,
    // the 36 `pg_stat_get_*` names PostgreSQL never had gone; then 1934, the 412 overloads a
    // call already reached; then 2592, the 658 functions behind operators; then 2595, lo_import
    // and lo_export; then 2598, the functions behind pg_lsn ± numeric; then 2599,
    // generate_series' four-argument overload; then 2606, the seven functions behind system
    // views (pg_cursor, pg_prepared_statement, pg_get_wait_events, …); then 2608, ts_stat's two;
    // then 2611, pg_get_replication_slots and the two halves of pg_timezone_abbrevs; then
    // 2616, pg_prepared_xact, pg_get_aios, pg_get_catalog_foreign_keys and two that refuse; then
    // 2622, the I/O functions of domains and enums; then 2640, the VARIADIC built-ins left out.
    assert_eq!(vals(&mut e, "SELECT count(*) FROM pg_proc"), vec!["2640"]);
    assert_eq!(
        vals(&mut e, "SELECT count(DISTINCT proname) FROM pg_proc"),
        // 9.0.0 — 574 to 807: the 233 I/O and access-method-handler
        // functions every `regproc` column names. They were absent, so
        // `pg_type.typinput` read `-` and a join to `pg_proc` found
        // nothing to point at.
        // 9.0.0 — then 807 to 800, the seven extension names this engine
        // no longer claims without the extension.
        // 9.2.0 — 800 to 884, the conversion functions; then 1033; then
        // 1079, the selectivity estimators; then 1130, the aggregates' parts;
        // then 1136, `pg_control_*`, `pg_hba_file_rules` and `pg_config`;
        // then 1138, the two privilege functions; then 1197, the
        // set-returning built-ins; then 1225, the large-object functions;
        // then 1226, unique_key_recheck; then 1190, without the 36 invented
        // `pg_stat_get_*` names; then 1462, the functions a call already reached; then 2120,
        // the functions behind operators; then 2122, lo_import and lo_export; then 2125, the
        // functions behind pg_lsn ± numeric; then 2132, the seven functions behind system views;
        // then 2133, ts_stat; then 2136, pg_get_replication_slots and pg_timezone_abbrevs' two;
        // then 2141, five more set-returning built-ins; then 2147, domains' and enums' I/O;
        // then 2155, the new names among the VARIADIC built-ins.
        vec!["2155"]
    );
    // Signatures byte for byte with PG18's for the same names.
    assert_eq!(
        vals(
            &mut e,
            "SELECT p.proname, p.pronargs, t.typname FROM pg_proc p \
             JOIN pg_type t ON t.oid = p.prorettype \
             WHERE p.proname IN ('acos','ascii','char_length','sqrt') ORDER BY 1, 3"
        ),
        // v7.39 (round 654) — `char_length` gained its second row when the
        // overload layer landed; PG18 has two (text and bpchar) and now so
        // does SPG.
        vec![
            "acos|1|float8",
            "ascii|1|int4",
            "char_length|1|int4",
            "char_length|1|int4",
            "sqrt|1|float8",
            "sqrt|1|numeric"
        ]
    );
}

/// Every row's return type resolves — the check that found the last gap.
#[test]
fn round638_no_row_is_orphaned_by_the_join() {
    let mut e = Engine::new();
    assert_eq!(
        vals(
            &mut e,
            "SELECT count(*) FROM pg_proc p JOIN pg_type t ON t.oid = p.prorettype"
        ),
        vec!["2640"],
        "as many as pg_proc has — nothing points at a type pg_type omits"
    );
}

/// The types that join needed, including four that were orphaned before
/// this round added anything.
#[test]
fn round638_pg_type_lists_the_pseudo_and_multirange_types() {
    let mut e = Engine::new();
    assert_eq!(
        vals(
            &mut e,
            "SELECT typname, oid, typtype FROM pg_type \
             WHERE typname IN ('anyelement','anyarray','record','regtype') ORDER BY 1"
        ),
        vec![
            "anyarray|2277|p",
            "anyelement|2283|p",
            "record|2249|p",
            "regtype|2206|b"
        ]
    );
    assert_eq!(
        vals(&mut e, "SELECT count(*) FROM pg_type WHERE typtype = 'm'"),
        vec!["6"],
        "the multirange family"
    );
    // The functions that were orphaned resolve now.
    assert_eq!(
        vals(
            &mut e,
            "SELECT p.proname, t.typname FROM pg_proc p JOIN pg_type t ON t.oid = p.prorettype \
             WHERE p.proname IN ('array_agg','lag','first_value') ORDER BY 1, 2 LIMIT 3"
        ),
        // v7.39 (round 654) — PG18 carries `array_agg|anyarray` TWICE, so
        // under `ORDER BY 1, 2 LIMIT 3` its first three are the two
        // array_aggs and first_value. SPG matches that now; the old
        // expectation was the shape from before the overload layer.
        vec![
            "array_agg|anyarray",
            "array_agg|anyarray",
            "first_value|anyelement"
        ]
    );
}
