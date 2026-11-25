//! 9.2.0 — a system catalog's whole-row value holds the catalog's own
//! columns, as on PostgreSQL 18.6, not the system columns (ctid, xmin, …)
//! SPG serves beside them; and an `oid` in JSON is a string, as PostgreSQL
//! writes every type it does not count as a number. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_catalog_row_holds_its_own_columns() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select (s.*)::text from pg_am s where amname = 'btree'",
                "(403,btree,bthandler,i)",
            ),
            (
                "select (s)::text from pg_am s where amname = 'hash'",
                "(405,hash,hashhandler,i)",
            ),
            (
                "select to_jsonb(r) - 'oid' from pg_roles r where rolname = 'pg_monitor'",
                "{\"rolname\": \"pg_monitor\", \"rolsuper\": false, \"rolconfig\": null, \"rolinherit\": true, \"rolcanlogin\": false, \"rolcreatedb\": false, \"rolpassword\": \"********\", \"rolbypassrls\": false, \"rolconnlimit\": -1, \"rolcreaterole\": false, \"rolvaliduntil\": null, \"rolreplication\": false}",
            ),
            (
                "select row_to_json(n)::jsonb ? 'ctid', row_to_json(n)::jsonb ? 'nspname' from pg_namespace n where nspname = 'public'",
                "f|t",
            ),
            (
                "select count(*) from jsonb_object_keys((select to_jsonb(c) from pg_class c where relname = 'pg_am'))",
                "34",
            ),
        ],
    );
}

#[test]
fn an_oid_is_a_string_in_json() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create table oj (o oid, r regclass, x xid, n int, b bigint, m money, t tid)",
                "",
            ),
            (
                "insert into oj values (5, 'pg_class', '7', 1, 2, 3, '(0,1)')",
                "",
            ),
            (
                "select row_to_json(oj) from oj",
                "{\"o\":\"5\",\"r\":\"pg_class\",\"x\":\"7\",\"n\":1,\"b\":2,\"m\":\"$3.00\",\"t\":\"(0,1)\"}",
            ),
            (
                "select to_jsonb(oj) from oj",
                "{\"b\": 2, \"m\": \"$3.00\", \"n\": 1, \"o\": \"5\", \"r\": \"pg_class\", \"t\": \"(0,1)\", \"x\": \"7\"}",
            ),
            (
                "select json_build_object('o', o, 'r', r), to_json(o), to_jsonb(r) from oj",
                "{\"o\" : \"5\", \"r\" : \"pg_class\"}|\"5\"|\"pg_class\"",
            ),
            (
                "select row_to_json(s) from (select o, 1::oid as p from oj) s",
                "{\"o\":\"5\",\"p\":\"1\"}",
            ),
            (
                "select row_to_json(n)::jsonb -> 'oid' from pg_namespace n where nspname = 'public'",
                "\"2200\"",
            ),
            (
                "select jsonb_build_array(o, n, 'x'::text) from oj",
                "[\"5\", 1, \"x\"]",
            ),
        ],
    );
}

/// `(x).*` of a FROM item's whole row, read directly or through a derived
/// table or CTE, a system catalog's included, expands into its columns.
#[test]
fn a_whole_rows_fields_expand() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create table xt (a int, b text)", ""),
            ("insert into xt values (1, 'p')", ""),
            ("select (x).* from xt x", "1|p"),
            ("select (x).* from (select x from xt x) s", "1|p"),
            ("with w as (select x from xt x) select (x).* from w", "1|p"),
            (
                "select (pg_am).* from pg_am where amname = 'heap'",
                "2|heap|heap_tableam_handler|t",
            ),
            (
                "select (x).* from pg_am x where amname = 'btree'",
                "403|btree|bthandler|i",
            ),
            (
                "select count(*) from (select (x).* from (select x from pg_am x) s) s2",
                "7",
            ),
            (
                "select (x).amname from (select x from pg_am x where amname = 'hash') s",
                "hash",
            ),
        ],
    );
}

/// `pg_subscription` lists its columns in PostgreSQL's order.
#[test]
fn pg_subscription_keeps_pgs_column_order() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select string_agg(attname, ',' order by attnum) from pg_attribute where attrelid = 'pg_subscription'::regclass and attnum > 0",
                "oid,subdbid,subskiplsn,subname,subowner,subenabled,subbinary,substream,subtwophasestate,subdisableonerr,subpasswordrequired,subrunasowner,subfailover,subconninfo,subslotname,subsynccommit,subpublications,suborigin",
            ),
            (
                "select string_agg(column_name, ',' order by ordinal_position) from information_schema.columns where table_name = 'pg_subscription'",
                "oid,subdbid,subskiplsn,subname,subowner,subenabled,subbinary,substream,subtwophasestate,subdisableonerr,subpasswordrequired,subrunasowner,subfailover,subconninfo,subslotname,subsynccommit,subpublications,suborigin",
            ),
            (
                "select count(*) from (select * from pg_subscription) s",
                "0",
            ),
            (
                "create subscription sb2 connection 'host=nowhere dbname=x' publication p1, p2 with (connect = false)",
                "",
            ),
            (
                "select subname, subenabled, subbinary, substream, subtwophasestate, subdisableonerr, subpasswordrequired, subrunasowner, subfailover, subconninfo, subslotname, subsynccommit, subpublications, suborigin, subskiplsn from pg_subscription",
                "sb2|f|f|p|d|f|t|f|f|host=nowhere dbname=x|sb2|off|{p1,p2}|any|0/0",
            ),
            (
                "select (s).subname, (s).subconninfo, (s).subpublications from pg_subscription s",
                "sb2|host=nowhere dbname=x|{p1,p2}",
            ),
        ],
    );
}
