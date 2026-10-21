//! 9.2.0 — CREATE TRIGGER needs the TRIGGER privilege on its table, and
//! CREATE POLICY and CREATE RULE need its owner, as on PostgreSQL 18.6.
//! SPG let any role add a trigger, a policy or a rule to another role's
//! table; a trigger's function then runs whenever the owner writes.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_trigger_policy_or_rule_needs_the_table_s_owner_or_grant() {
    check(NON_OWNERS);
}

// the kind of relation is asked before the privilege, the privilege
// before the WHEN clause and the function
#[test]
fn checks_come_in_postgresql_s_order() {
    check(ORDER);
}

const NON_OWNERS: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    ("create table sa.t (a int)", "CREATE TABLE"),
    (
        "create function public.tf() returns trigger language plpgsql as 'begin return new; end'",
        "CREATE FUNCTION",
    ),
    (
        "create trigger tr before insert on sa.t for each row execute function public.tf()",
        "CREATE TRIGGER",
    ),
    ("create role nob login", "CREATE ROLE"),
    ("grant usage on schema sa to nob", "GRANT"),
    ("grant select, insert on sa.t to nob", "GRANT"),
    ("set role nob", "SET"),
    (
        "create trigger tr2 before insert on sa.t for each row execute function public.tf()",
        "ERROR:  42501: permission denied for table t",
    ),
    (
        "create policy p on sa.t",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "alter table sa.t enable row level security",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "create index on sa.t (a)",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "create rule r as on insert to sa.t do also nothing",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "alter table sa.t disable trigger tr",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "alter table sa.t enable trigger tr",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "alter trigger tr on sa.t rename to tr3",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "drop trigger tr on sa.t",
        "ERROR:  42501: must be owner of relation t",
    ),
    (
        "comment on trigger tr on sa.t is 'x'",
        "ERROR:  42501: must be owner of relation t",
    ),
    (
        "create statistics st on a, a from sa.t",
        "ERROR:  42501: must be owner of table t",
    ),
    ("reset role", "RESET"),
    ("grant trigger on sa.t to nob", "GRANT"),
    ("set role nob", "SET"),
    (
        "create trigger tr4 before insert on sa.t for each row execute function public.tf()",
        "CREATE TRIGGER",
    ),
    (
        "drop trigger tr4 on sa.t",
        "ERROR:  42501: must be owner of relation t",
    ),
    ("reset role", "RESET"),
    (
        "select tgname from pg_trigger where tgrelid = 'sa.t'::regclass and not tgisinternal order by 1",
        "tr\ntr4",
    ),
    ("select polname from pg_policy order by 1", ""),
];

const ORDER: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("create view v as select a from t", "CREATE VIEW"),
    (
        "create function public.tf() returns trigger language plpgsql as 'begin return new; end'",
        "CREATE FUNCTION",
    ),
    ("create role nob login", "CREATE ROLE"),
    ("grant select, insert on t to nob", "GRANT"),
    ("grant select on v to nob", "GRANT"),
    ("set role nob", "SET"),
    (
        "create trigger x1 instead of insert on t for each row execute function public.tf()",
        "ERROR:  42809: \"t\" is a table\nDETAIL:  Tables cannot have INSTEAD OF triggers.",
    ),
    (
        "create trigger x2 before insert on v for each row execute function public.tf()",
        "ERROR:  42809: \"v\" is a view\nDETAIL:  Views cannot have row-level BEFORE or AFTER triggers.",
    ),
    (
        "create trigger x3 before insert on t for each row execute function public.nosuch()",
        "ERROR:  42501: permission denied for table t",
    ),
    (
        "create trigger x4 before insert on t for each row when (new.zz > 0) execute function public.tf()",
        "ERROR:  42501: permission denied for table t",
    ),
    (
        "create trigger x5 before insert on nosuch for each row execute function public.tf()",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "create trigger x6 instead of insert on v for each row execute function public.tf()",
        "ERROR:  42501: permission denied for view v",
    ),
    (
        "create policy p1 on t using (zz > 0)",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "create policy p2 on nosuch",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "create rule r1 as on select to t do instead select 1",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "create rule r2 as on insert to nosuch do nothing",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "create rule r3 as on insert to t do also insert into nosuch values (1)",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "create rule r4 as on insert to v do instead nothing",
        "ERROR:  42501: must be owner of view v",
    ),
];
