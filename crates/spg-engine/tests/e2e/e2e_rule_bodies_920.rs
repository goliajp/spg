//! 9.2.0 — CREATE RULE reads its commands when the rule is made, as
//! PostgreSQL 18.6 does: a relation, a column written and a column of NEW
//! or OLD that is not there fail the CREATE, before the owner is asked.
//! SPG stored such a rule and failed only when it fired. A rule's
//! `DO (cmd; cmd)` split at its first `;` and was a syntax error.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn what_a_rule_names_must_be_there() {
    check(RULE_BODIES);
}

#[test]
fn a_rule_runs_each_of_its_commands() {
    check(MANY_COMMANDS);
}

// a view's NEW and OLD are its columns, which the rule reads as they are
#[test]
fn a_rule_on_a_view_reads_new_and_old() {
    check(VIEW_RULES);
}

const RULE_BODIES: &[(&str, &str)] = &[
    ("create table t (a int, id int)", "CREATE TABLE"),
    ("create table lg (x int)", "CREATE TABLE"),
    (
        "create rule ra as on insert to t do also insert into nosuch values (1)",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "create rule rb as on insert to t do also insert into lg (zz) values (new.a)",
        "ERROR:  42703: column \"zz\" of relation \"lg\" does not exist",
    ),
    (
        "create rule rc as on insert to t do also insert into lg (x) values (new.a)",
        "CREATE RULE",
    ),
    (
        "create rule rd as on delete to t do also delete from nosuch2 where x = old.a",
        "ERROR:  42P01: relation \"nosuch2\" does not exist",
    ),
    (
        "create rule re as on update to t do also update t set zz = 1",
        "ERROR:  42703: column \"zz\" of relation \"t\" does not exist",
    ),
    (
        "create rule rf as on update to t do also update nosuch3 set x = 1",
        "ERROR:  42P01: relation \"nosuch3\" does not exist",
    ),
    (
        "create rule rg as on insert to t do instead select * from nosuch4",
        "ERROR:  42P01: relation \"nosuch4\" does not exist",
    ),
    (
        "create rule rh as on insert to t do also insert into lg values (new.zz)",
        "ERROR:  42703: column new.zz does not exist",
    ),
    (
        "create rule ri as on update to t do also update lg set x = new.a where x = old.id",
        "CREATE RULE",
    ),
    (
        "create rule rj as on insert to t do also (insert into lg values (1); insert into nosuch5 values (2))",
        "ERROR:  42P01: relation \"nosuch5\" does not exist",
    ),
    (
        "select rulename from pg_rules where tablename = 't' order by 1",
        "rc\nri",
    ),
];

const MANY_COMMANDS: &[(&str, &str)] = &[
    ("create table t (a int, id int)", "CREATE TABLE"),
    ("create table lg (x int)", "CREATE TABLE"),
    (
        "create rule rk as on insert to t do also (insert into lg values (1); insert into lg values (2))",
        "CREATE RULE",
    ),
    (
        "create rule rl as on delete to t do also (insert into lg values (old.a))",
        "CREATE RULE",
    ),
    (
        "create rule rm as on update to t do also (insert into lg values (new.a); delete from lg where x = old.a;)",
        "CREATE RULE",
    ),
    ("insert into t values (5, 1)", "INSERT 0 1"),
    ("update t set a = 6", "UPDATE 1"),
    ("select x from lg order by 1", "1\n2\n6"),
    (
        "select rulename from pg_rules where tablename = 't' order by 1",
        "rk\nrl\nrm",
    ),
];

const VIEW_RULES: &[(&str, &str)] = &[
    ("create table base (a int)", "CREATE TABLE"),
    ("create table lg (x int)", "CREATE TABLE"),
    ("create view v as select a from base", "CREATE VIEW"),
    (
        "create rule rv as on insert to v do instead insert into lg values (new.a)",
        "CREATE RULE",
    ),
    ("insert into v values (7)", "INSERT 0 1"),
    ("select x from lg", "7"),
];
