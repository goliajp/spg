//! 9.2.0 — the set-returning built-ins behind PostgreSQL 18.6's system
//! views, called by their own names: pg_cursor(), pg_prepared_statement(),
//! pg_get_wait_events(), pg_get_wal_resource_managers(),
//! pg_get_loaded_modules(), pg_available_wal_summaries() and
//! pg_ls_summariesdir(). SPG answered each with `function … does not
//! exist`. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn the_functions_behind_the_views_answer() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("SELECT count(*) FROM pg_cursor()", "0"),
        ("PREPARE p1 AS SELECT 1", ""),
        (
            "SELECT name, parameter_types, from_sql FROM pg_prepared_statement()",
            "p1|{}|t",
        ),
        (
            "SELECT count(*), count(DISTINCT type) FROM pg_get_wait_events()",
            "274|9",
        ),
        (
            "SELECT * FROM pg_get_wait_events() WHERE name = 'ClientRead'",
            "Client|ClientRead|Waiting to read data from the client",
        ),
        (
            "SELECT string_agg(rm_id || ':' || rm_name, ',' ORDER BY rm_id) FROM pg_get_wal_resource_managers()",
            "0:XLOG,1:Transaction,2:Storage,3:CLOG,4:Database,5:Tablespace,6:MultiXact,7:RelMap,\
             8:Standby,9:Heap2,10:Heap,11:Btree,12:Hash,13:Gin,14:Gist,15:Sequence,16:SPGist,\
             17:BRIN,18:CommitTs,19:ReplicationOrigin,20:Generic,21:LogicalMessage",
        ),
        ("SELECT count(*) FROM pg_get_loaded_modules()", "0"),
        ("SELECT count(*) FROM pg_available_wal_summaries()", "0"),
        ("SELECT count(*) FROM pg_ls_summariesdir()", "0"),
        (
            "SELECT string_agg(proname || '|' || prorows || '|' || provolatile::text, ',' ORDER BY proname) \
             FROM pg_proc WHERE oid IN (2511, 2510, 6318, 6224, 6353, 6321, 6400)",
            "pg_available_wal_summaries|100|v,pg_cursor|1000|s,pg_get_loaded_modules|10|v,\
             pg_get_wait_events|250|v,pg_get_wal_resource_managers|50|v,pg_ls_summariesdir|20|v,\
             pg_prepared_statement|1000|s",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

/// The replication slots the pg_replication_slots view joins to
/// pg_database (pg_timezone_abbrevs' two halves need the host's zone
/// database, which the server test reads).
#[test]
fn the_function_behind_the_slots_answers() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT pg_create_logical_replication_slot('s1', 'pgoutput')",
            "s1",
        ),
        (
            "SELECT slot_name, plugin, slot_type, temporary, active FROM pg_get_replication_slots()",
            "s1|pgoutput|logical|f|f",
        ),
        // the view is the function joined to pg_database, its datoid named
        (
            "SELECT count(*) FROM pg_get_replication_slots() g JOIN pg_database d ON d.oid = g.datoid \
             JOIN pg_replication_slots v ON v.slot_name = g.slot_name AND v.database = d.datname",
            "1",
        ),
        (
            "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc WHERE oid IN (6401, 2599, 3781)",
            "pg_get_replication_slots,pg_timezone_abbrevs_abbrevs,pg_timezone_abbrevs_zone",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
