//! 9.2.0 — a domain's constraints as PostgreSQL 18.6 manages them: a CHECK
//! added NOT VALID and validated later, a NOT NULL added, named, renamed and
//! dropped by its name, and a constraint checked against the stored values
//! refused while a column holds the domain in an array. Expected values,
//! SQLSTATEs included, are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_domain_constraint_is_managed_as_on_pg() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create domain dn as int check (value > -10)", ""),
            ("create table nt (c dn)", ""),
            ("insert into nt values (-1)", ""),
            (
                "alter domain dn add constraint p check (value > 0) not valid",
                "",
            ),
            (
                "select conname, convalidated, pg_get_constraintdef(oid) from pg_constraint where contypid = 'dn'::regtype order by 1",
                "dn_check|t|CHECK ((VALUE > '-10'::integer))\np|f|CHECK ((VALUE > 0)) NOT VALID",
            ),
            (
                "insert into nt values (-2)",
                "ERROR:  23514: value for domain dn violates check constraint \"p\"",
            ),
            (
                "alter domain dn validate constraint p",
                "ERROR:  23514: column \"c\" of table \"nt\" contains values that violate the new constraint",
            ),
            ("update nt set c = 1", ""),
            ("alter domain dn validate constraint p", ""),
            (
                "alter domain dn validate constraint nope",
                "ERROR:  42704: constraint \"nope\" of domain \"dn\" does not exist",
            ),
            (
                "select conname, convalidated from pg_constraint where contypid = 'dn'::regtype order by 1",
                "dn_check|t\np|t",
            ),
            ("create domain dm as int", ""),
            ("alter domain dm add constraint nn not null", ""),
            (
                "alter domain dm add constraint q check (value > 0) not valid",
                "",
            ),
            ("alter domain dm add not null", ""),
            (
                "select conname, contype, convalidated from pg_constraint where contypid = 'dm'::regtype order by 1",
                "nn|n|t\nq|c|f",
            ),
            ("create table na (g dn[])", ""),
            (
                "alter domain dn add constraint q check (value < 100)",
                "ERROR:  0A000: cannot alter type \"dn\" because column \"na.g\" uses it",
            ),
            (
                "alter domain dn add constraint q2 check (value < 100) not valid",
                "",
            ),
            (
                "alter domain dn validate constraint q2",
                "ERROR:  0A000: cannot alter type \"dn\" because column \"na.g\" uses it",
            ),
            (
                "alter domain dn set not null",
                "ERROR:  0A000: cannot alter type \"dn\" because column \"na.g\" uses it",
            ),
            ("create domain dz as dn", ""),
            ("create table nz (z dz[])", ""),
            ("drop table na", ""),
            (
                "alter domain dn add constraint q3 check (value < 100)",
                "ERROR:  0A000: cannot alter type \"dz\" because column \"nz.z\" uses it",
            ),
            ("create domain d1 as int not null", ""),
            (
                "create domain d2 as int constraint mynn not null check (value > 0)",
                "",
            ),
            ("create domain d3 as int", ""),
            ("alter domain d3 set not null", ""),
            (
                "select t.typname, conname, contype, convalidated, pg_get_constraintdef(c.oid) from pg_constraint c join pg_type t on t.oid = c.contypid where t.typname in ('d1','d2','d3') order by 1, 2",
                "d1|d1_not_null|n|t|NOT NULL\nd2|d2_check|c|t|CHECK ((VALUE > 0))\nd2|mynn|n|t|NOT NULL\nd3|d3_not_null|n|t|NOT NULL",
            ),
            ("alter domain d2 drop constraint mynn", ""),
            ("select typnotnull from pg_type where typname = 'd2'", "f"),
            ("alter domain d3 drop not null", ""),
            (
                "select count(*) from pg_constraint c join pg_type t on t.oid = c.contypid where t.typname = 'd3'",
                "0",
            ),
            ("alter domain d1 rename constraint d1_not_null to x", ""),
            (
                "select conname from pg_constraint c join pg_type t on t.oid = c.contypid where t.typname = 'd1'",
                "x",
            ),
            (
                "create domain e2 as int constraint a not null constraint b not null",
                "ERROR:  42P17: redundant NOT NULL constraint definition",
            ),
        ],
    );
}

#[test]
fn what_a_domain_constraint_is_survives_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create domain dn as int constraint mynn not null check (value > -10)",
        "create table nt (c dn)",
        "insert into nt values (-1)",
        "alter domain dn add constraint p check (value > 0) not valid",
        "create domain dm as text",
        "alter domain dm add constraint q not null",
        "create domain dr as int",
        "alter domain dr add constraint r1 check (value <> 0) not valid",
        "alter domain dr rename constraint r1 to r2",
        "checkpoint",
    ] {
        ok(&mut s, sql);
    }
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "select t.typname, conname, contype, convalidated, pg_get_constraintdef(c.oid) from pg_constraint c join pg_type t on t.oid = c.contypid where t.typname in ('dn', 'dm', 'dr') order by 1, 2",
                "dm|q|n|t|NOT NULL\ndn|dn_check|c|t|CHECK ((VALUE > '-10'::integer))\ndn|mynn|n|t|NOT NULL\ndn|p|c|f|CHECK ((VALUE > 0)) NOT VALID\ndr|r2|c|f|CHECK ((VALUE <> 0)) NOT VALID",
            ),
            (
                "insert into nt values (-2)",
                "ERROR:  23514: value for domain dn violates check constraint \"p\"",
            ),
            (
                "alter domain dn validate constraint p",
                "ERROR:  23514: column \"c\" of table \"nt\" contains values that violate the new constraint",
            ),
            ("alter domain dn drop constraint mynn", ""),
            ("insert into nt values (null)", ""),
            ("select typnotnull from pg_type where typname = 'dn'", "f"),
        ],
    );
}
