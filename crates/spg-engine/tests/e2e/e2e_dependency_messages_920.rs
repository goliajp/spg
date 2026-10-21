//! 9.2.0 — what refuses a DROP or an ALTER, worded as PostgreSQL 18.6
//! words it: the foreign keys pointing at a table are listed with the
//! views reading it, in the order they were made, and a domain's refusal
//! names the domain bare when the search path reaches it. (What CASCADE
//! takes is a NOTICE; the server's tests read those.)

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_domain_is_named_as_the_path_shows_it() {
    check(DOMAIN_NAMES);
}

#[test]
fn constraints_and_views_hold_back_a_drop_together() {
    check(FOREIGN_KEY_NOTICES);
    check(IN_ORDER_MADE);
    check(BY_WHEN_MADE);
    // a foreign key added to an older table is as old as the ALTER
    check(ADDED_LATER);
}

#[test]
fn a_column_type_change_names_the_first_view() {
    check(COLUMN_TYPE_VIEWS);
}

const DOMAIN_NAMES: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    (
        "create domain sa.pos as int check (value > 0)",
        "CREATE DOMAIN",
    ),
    ("create domain sa.nn as int not null", "CREATE DOMAIN"),
    (
        "create domain sa.pc as sa.pos check (value < 100)",
        "CREATE DOMAIN",
    ),
    ("create table sa.t (p sa.pos, q sa.nn)", "CREATE TABLE"),
    ("create domain pd as int check (value > 0)", "CREATE DOMAIN"),
    ("set search_path = sa", "SET"),
    (
        "select (-1)::pos",
        "ERROR:  23514: value for domain pos violates check constraint \"pos_check\"",
    ),
    (
        "select null::nn",
        "ERROR:  23502: domain nn does not allow null values",
    ),
    (
        "select 200::pc",
        "ERROR:  23514: value for domain pc violates check constraint \"pc_check\"",
    ),
    (
        "insert into t values (-1, 1)",
        "ERROR:  23514: value for domain pos violates check constraint \"pos_check\"",
    ),
    (
        "insert into t values (1, null)",
        "ERROR:  23502: domain nn does not allow null values",
    ),
    ("reset search_path", "RESET"),
    (
        "select (-1)::sa.pos",
        "ERROR:  23514: value for domain sa.pos violates check constraint \"pos_check\"",
    ),
    (
        "select null::sa.nn",
        "ERROR:  23502: domain sa.nn does not allow null values",
    ),
    (
        "insert into sa.t values (-1, 1)",
        "ERROR:  23514: value for domain sa.pos violates check constraint \"pos_check\"",
    ),
    (
        "insert into sa.t values (1, null)",
        "ERROR:  23502: domain sa.nn does not allow null values",
    ),
    (
        "select (-1)::pd",
        "ERROR:  23514: value for domain pd violates check constraint \"pd_check\"",
    ),
    ("create schema \"Odd\"", "CREATE SCHEMA"),
    (
        "create domain \"Odd\".\"Dm\" as int check (value > 0)",
        "CREATE DOMAIN",
    ),
    (
        "select (-1)::\"Odd\".\"Dm\"",
        "ERROR:  23514: value for domain \"Odd\".\"Dm\" violates check constraint \"Dm_check\"",
    ),
];

const FOREIGN_KEY_NOTICES: &[(&str, &str)] = &[
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table c (pid int references p)", "CREATE TABLE"),
    ("drop table p cascade", "DROP TABLE"),
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table c2 (pid int references p)", "CREATE TABLE"),
    (
        "create table c3 (pid int constraint c3_to_p references p, qid int references p)",
        "CREATE TABLE",
    ),
    ("drop table p cascade", "DROP TABLE"),
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table c4 (pid int references p)", "CREATE TABLE"),
    ("create view vp as select id from p", "CREATE VIEW"),
    ("create view vvp as select id from vp", "CREATE VIEW"),
    ("drop table p cascade", "DROP TABLE"),
    ("create schema sa", "CREATE SCHEMA"),
    ("create table sa.p (id int primary key)", "CREATE TABLE"),
    (
        "create table sa.c (pid int references sa.p)",
        "CREATE TABLE",
    ),
    ("drop table sa.p cascade", "DROP TABLE"),
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table c5 (pid int references p)", "CREATE TABLE"),
    ("drop table p, c5 cascade", "DROP TABLE"),
];

const IN_ORDER_MADE: &[(&str, &str)] = &[
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create view vp as select id from p", "CREATE VIEW"),
    ("create table c (pid int references p)", "CREATE TABLE"),
    ("create view vp2 as select id from p", "CREATE VIEW"),
    (
        "drop table p",
        "ERROR:  2BP01: cannot drop table p because other objects depend on it\nDETAIL:  view vp depends on table p\nconstraint c_pid_fkey on table c depends on table p\nview vp2 depends on table p\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("drop table p cascade", "DROP TABLE"),
    ("create table q (id int primary key)", "CREATE TABLE"),
    ("create table d (qid int references q)", "CREATE TABLE"),
    ("create view vq as select id from q", "CREATE VIEW"),
    (
        "drop table q",
        "ERROR:  2BP01: cannot drop table q because other objects depend on it\nDETAIL:  constraint d_qid_fkey on table d depends on table q\nview vq depends on table q\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
];

const COLUMN_TYPE_VIEWS: &[(&str, &str)] = &[
    ("create table t (a int, b int)", "CREATE TABLE"),
    ("create view vb as select b from t", "CREATE VIEW"),
    ("create view va2 as select a from t", "CREATE VIEW"),
    ("create view va1 as select a, b from t", "CREATE VIEW"),
    ("create view vv as select a from va2", "CREATE VIEW"),
    (
        "alter table t alter column a type bigint",
        "ERROR:  0A000: cannot alter type of a column used by a view or rule\nDETAIL:  rule _RETURN on view va2 depends on column \"a\"",
    ),
    (
        "alter table t alter column b type bigint",
        "ERROR:  0A000: cannot alter type of a column used by a view or rule\nDETAIL:  rule _RETURN on view vb depends on column \"b\"",
    ),
    ("create schema sa", "CREATE SCHEMA"),
    ("create table sa.u (a int)", "CREATE TABLE"),
    ("create view sa.vu as select a from sa.u", "CREATE VIEW"),
    (
        "alter table sa.u alter column a type text",
        "ERROR:  0A000: cannot alter type of a column used by a view or rule\nDETAIL:  rule _RETURN on view sa.vu depends on column \"a\"",
    ),
];

const BY_WHEN_MADE: &[(&str, &str)] = &[
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table z1 (pid int references p)", "CREATE TABLE"),
    ("create table a1 (pid int references p)", "CREATE TABLE"),
    (
        "drop table p",
        "ERROR:  2BP01: cannot drop table p because other objects depend on it\nDETAIL:  constraint z1_pid_fkey on table z1 depends on table p\nconstraint a1_pid_fkey on table a1 depends on table p\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
];

const ADDED_LATER: &[(&str, &str)] = &[
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table z1 (pid int)", "CREATE TABLE"),
    ("create table a1 (pid int references p)", "CREATE TABLE"),
    (
        "alter table z1 add foreign key (pid) references p",
        "ALTER TABLE",
    ),
    (
        "drop table p",
        "ERROR:  2BP01: cannot drop table p because other objects depend on it\nDETAIL:  constraint a1_pid_fkey on table a1 depends on table p\nconstraint z1_pid_fkey on table z1 depends on table p\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
];
