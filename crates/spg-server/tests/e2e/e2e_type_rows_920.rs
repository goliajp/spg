//! 9.2.0 — the `pg_type` rows of the types that are not built in, as
//! PostgreSQL 18.6 lists them: information_schema's domains and view row
//! types, and a user enum's, row type's and domain's I/O functions, category,
//! layout and collation, with a domain column's in `pg_attribute`. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

/// `information_schema`'s domains and each view's row type are in `pg_type`,
/// with their array types, as PostgreSQL 18.6 lists them.
#[test]
fn information_schemas_types_are_listed() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select count(*), count(*) filter (where typtype = 'c'), count(*) filter (where typtype = 'd'), count(*) filter (where typcategory = 'A') from pg_type where typnamespace = 'information_schema'::regnamespace",
                "148|69|5|74",
            ),
            (
                "select t.oid, t.typname, t.typlen, t.typbyval, t.typtype, t.typcategory, t.typrelid::regclass, t.typelem, t.typarray, t.typinput, t.typoutput, t.typreceive, t.typsend, t.typanalyze, t.typalign, t.typstorage, t.typbasetype, t.typtypmod, t.typndims, t.typcollation, t.typdefault from pg_type t where t.oid in (13306, 13307, 13310, 13312, 13318, 13320, 13382, 13383) order by 1",
                "13306|_cardinal_number|-1|f|b|A|-|13307|0|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|0|-1|0|0|NULL\n13307|cardinal_number|4|t|d|N|-|0|13306|domain_in|int4out|domain_recv|int4send|-|i|p|23|-1|0|0|NULL\n13310|character_data|-1|f|d|S|-|0|13309|domain_in|varcharout|domain_recv|varcharsend|-|i|x|1043|-1|0|950|NULL\n13312|sql_identifier|64|f|d|S|-|0|13311|domain_in|nameout|domain_recv|namesend|-|c|p|19|-1|0|950|NULL\n13318|time_stamp|8|t|d|D|-|0|13317|domain_in|timestamptz_out|domain_recv|timestamptz_send|-|d|p|1184|2|0|0|CURRENT_TIMESTAMP(2)\n13320|yes_or_no|-1|f|d|S|-|0|13319|domain_in|varcharout|domain_recv|varcharsend|-|i|x|1043|7|0|950|NULL\n13382|_columns|-1|f|b|A|-|13383|0|array_in|array_out|array_recv|array_send|array_typanalyze|d|x|0|-1|0|0|NULL\n13383|columns|-1|f|c|C|information_schema.columns|0|13382|record_in|record_out|record_recv|record_send|-|d|x|0|-1|0|0|NULL",
            ),
            (
                "select count(*) from pg_class c where c.relnamespace = 'information_schema'::regnamespace and not exists (select 1 from pg_type t where t.oid = c.reltype and t.typrelid = c.oid)",
                "0",
            ),
            (
                "select pg_typeof(x), pg_typeof(array[x]) from information_schema.schemata x limit 1",
                "information_schema.schemata|information_schema.schemata[]",
            ),
            (
                "select pg_typeof(x) from (select x from information_schema.tables x) s limit 1",
                "information_schema.tables",
            ),
        ],
    );
}

/// A type that is not built in reads and writes through its kind's functions;
/// a domain is otherwise its base type: category, layout, analyser, collation.
#[test]
fn a_user_types_row_takes_what_it_is_made_of() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type ue as enum ('a')", ""),
            ("create type uc as (a int, b text)", ""),
            ("create table ut (a int)", ""),
            ("create view uv as select 1 as x", ""),
            ("create domain ud1 as int", ""),
            ("create domain ud2 as ud1", ""),
            ("create domain ud3 as ue", ""),
            ("create domain ud4 as uc", ""),
            ("create domain ud5 as int[]", ""),
            ("create domain ud6 as varchar(5) default 'x'", ""),
            ("create domain ud7 as numeric(8,2)", ""),
            ("create domain ud8 as text collate \"C\"", ""),
            ("create domain zb as varchar(4)", ""),
            ("create domain ab as zb", ""),
            (
                "select t.typname, t.typlen, t.typbyval, t.typtype, t.typcategory, t.typsubscript, t.typinput, t.typoutput, t.typreceive, t.typsend, t.typanalyze, t.typalign, t.typstorage, t.typtypmod, t.typndims, t.typcollation from pg_type t where t.typnamespace = 'public'::regnamespace order by t.typname",
                "_ab|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|100\n_uc|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|d|x|-1|0|0\n_ud1|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|0\n_ud2|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|0\n_ud3|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|0\n_ud4|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|d|x|-1|0|0\n_ud5|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|0\n_ud6|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|100\n_ud7|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|0\n_ud8|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|950\n_ue|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|0\n_ut|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|d|x|-1|0|0\n_uv|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|d|x|-1|0|0\n_zb|-1|f|b|A|array_subscript_handler|array_in|array_out|array_recv|array_send|array_typanalyze|i|x|-1|0|100\nab|-1|f|d|S|-|domain_in|varcharout|domain_recv|varcharsend|-|i|x|-1|0|100\nuc|-1|f|c|C|-|record_in|record_out|record_recv|record_send|-|d|x|-1|0|0\nud1|4|t|d|N|-|domain_in|int4out|domain_recv|int4send|-|i|p|-1|0|0\nud2|4|t|d|N|-|domain_in|int4out|domain_recv|int4send|-|i|p|-1|0|0\nud3|4|t|d|E|-|domain_in|enum_out|domain_recv|enum_send|-|i|p|-1|0|0\nud4|-1|f|d|C|-|domain_in|record_out|domain_recv|record_send|-|d|x|-1|0|0\nud5|-1|f|d|A|-|domain_in|array_out|domain_recv|array_send|array_typanalyze|i|x|-1|1|0\nud6|-1|f|d|S|-|domain_in|varcharout|domain_recv|varcharsend|-|i|x|9|0|100\nud7|-1|f|d|N|-|domain_in|numeric_out|domain_recv|numeric_send|-|i|m|524294|0|0\nud8|-1|f|d|S|-|domain_in|textout|domain_recv|textsend|-|i|x|-1|0|950\nue|4|t|e|E|-|enum_in|enum_out|enum_recv|enum_send|-|i|p|-1|0|0\nut|-1|f|c|C|-|record_in|record_out|record_recv|record_send|-|d|x|-1|0|0\nuv|-1|f|c|C|-|record_in|record_out|record_recv|record_send|-|d|x|-1|0|0\nzb|-1|f|d|S|-|domain_in|varcharout|domain_recv|varcharsend|-|i|x|8|0|100",
            ),
        ],
    );
}

/// A column of a domain over an enum or a composite has that type's layout
/// and collation, so pg_dump writes neither a COLLATE nor a SET STORAGE.
#[test]
fn a_domain_columns_layout_is_its_declared_bases() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type ue as enum ('a')", ""),
            ("create type uc as (a int, b text)", ""),
            ("create table ut (a int)", ""),
            ("create view uv as select 1 as x", ""),
            ("create domain ud1 as int", ""),
            ("create domain ud2 as ud1", ""),
            ("create domain ud3 as ue", ""),
            ("create domain ud4 as uc", ""),
            ("create domain ud5 as int[]", ""),
            ("create domain ud6 as varchar(5) default 'x'", ""),
            ("create domain ud7 as numeric(8,2)", ""),
            ("create domain ud8 as text collate \"C\"", ""),
            ("create domain zb as varchar(4)", ""),
            ("create domain ab as zb", ""),
            (
                "create table uses (a ud1, b ud3, c ud4, d ud5, e ud6, f ud7, g ud8, h ab, i ud2[])",
                "",
            ),
            ("create view usesv as select a, b, e from uses", ""),
            (
                "create table uses2 (a ue, b uc, c ue[], d uc[], e ud3[])",
                "",
            ),
            (
                "select c.relname, a.attname, a.atttypid::regtype, a.attlen, a.attbyval, a.attalign, a.attstorage, a.attcollation, a.atttypmod, a.attndims from pg_attribute a join pg_class c on c.oid = a.attrelid where c.relname in ('uses', 'uses2', 'usesv') and a.attnum > 0 order by 1, a.attnum",
                "uses|a|ud1|4|t|i|p|0|-1|0\nuses|b|ud3|4|t|i|p|0|-1|0\nuses|c|ud4|-1|f|d|x|0|-1|0\nuses|d|ud5|-1|f|i|x|0|-1|0\nuses|e|ud6|-1|f|i|x|100|-1|0\nuses|f|ud7|-1|f|i|m|0|-1|0\nuses|g|ud8|-1|f|i|x|950|-1|0\nuses|h|ab|-1|f|i|x|100|-1|0\nuses|i|ud2[]|-1|f|i|x|0|-1|1\nuses2|a|ue|4|t|i|p|0|-1|0\nuses2|b|uc|-1|f|d|x|0|-1|0\nuses2|c|ue[]|-1|f|i|x|0|-1|1\nuses2|d|uc[]|-1|f|d|x|0|-1|1\nuses2|e|ud3[]|-1|f|i|x|0|-1|1\nusesv|a|ud1|4|t|i|p|0|-1|0\nusesv|b|ud3|4|t|i|p|0|-1|0\nusesv|e|ud6|-1|f|i|x|100|-1|0",
            ),
        ],
    );
}

/// The functions a domain and an enum read and write through are `pg_proc` rows.
#[test]
fn a_domains_and_an_enums_io_functions_are_listed() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select oid, proname, pronargs, prorettype::regtype, proargtypes::regtype[]::text from pg_proc where proname in ('domain_in', 'domain_recv', 'enum_in', 'enum_out', 'enum_recv', 'enum_send') order by oid",
                "2597|domain_in|3|\"any\"|[0:2]={cstring,oid,integer}\n2598|domain_recv|3|\"any\"|[0:2]={internal,oid,integer}\n3506|enum_in|2|anyenum|[0:1]={cstring,oid}\n3507|enum_out|1|cstring|[0:0]={anyenum}\n3532|enum_recv|2|anyenum|[0:1]={internal,oid}\n3533|enum_send|1|bytea|[0:0]={anyenum}",
            ),
            (
                "select count(*) from pg_type t where not exists (select 1 from pg_proc p where p.oid = t.typinput) or not exists (select 1 from pg_proc p where p.oid = t.typreceive)",
                "20",
            ),
        ],
    );
}
