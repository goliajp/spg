//! 9.2.0 — the expressions a table, an index, a domain, a policy and a
//! trigger keep name a user collation by what it is, as PostgreSQL 18.6
//! keeps its oid: a bare name binds to the schema the path found it in
//! when the expression is made, and a schema-qualified one follows the
//! collation through `ALTER SCHEMA … RENAME`, `ALTER COLLATION … RENAME TO`
//! and `… SET SCHEMA`. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, reconnect, start};
use crate::e2e_table_locks_920::unique_dir;

const CHECK_FAILS: &str =
    "ERROR:  23514: new row for relation \"ck\" violates check constraint \"ck_x_check\"";
const DOMAIN_FAILS: &str =
    "ERROR:  23514: value for domain dm violates check constraint \"dm_check\"";

/// What reads `at`, the collation as `pg_get_*` writes it, and inserts
/// that only `und`'s order lets through ('a' sorts before 'B' there, after
/// it bytewise).
fn reads(at: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "insert into public.ck (x, z) values ('C', 'C') returning x, y, z",
            "C|q|C".into(),
        ),
        (
            "insert into public.ck (x, z) values ('a', 'a')",
            CHECK_FAILS.into(),
        ),
        (
            "select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'public.ck'::regclass",
            format!("CHECK (((x COLLATE {at}) > 'B'::text))"),
        ),
        (
            "select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'public.ck'::regclass",
            format!("('q'::text COLLATE {at})"),
        ),
        (
            "select pg_get_indexdef('public.ck_p'::regclass)",
            format!(
                "CREATE INDEX ck_p ON public.ck USING btree (z) WHERE ((z COLLATE {at}) > 'B'::text)"
            ),
        ),
        (
            "select qual from pg_policies where policyname = 'pol'",
            format!("((x COLLATE {at}) > 'B'::text)"),
        ),
        (
            "select pg_get_constraintdef(c.oid), pg_get_expr(t.typdefaultbin, 0) from pg_constraint c \
             join pg_type t on t.oid = c.contypid where t.typname = 'dm'",
            format!("CHECK (((VALUE COLLATE {at}) > 'B'::text))|('w'::text COLLATE {at})"),
        ),
        (
            "insert into public.dt (id) values (1) returning d",
            "w".into(),
        ),
        ("insert into public.dt values (2, 'a')", DOMAIN_FAILS.into()),
        (
            "insert into public.dt values (3, 'C') returning d",
            "C".into(),
        ),
    ]
}

fn run(s: &mut std::net::TcpStream, cases: &[(&str, String)]) {
    let cases: Vec<(&str, &str)> = cases.iter().map(|(q, w)| (*q, w.as_str())).collect();
    check(s, &cases);
}

fn objects(c: &str) -> Vec<String> {
    [
        "create table public.ck (x text check (x collate C > 'B'), y text default ('q' collate C), z text)",
        "create index ck_p on public.ck (z) where z collate C > 'B'",
        "create domain public.dm as text default ('w' collate C) check (value collate C > 'B')",
        "create table public.dt (id int, d public.dm)",
        "alter table public.ck enable row level security",
        "alter table public.ck force row level security",
        "create policy pol on public.ck using (x collate C > 'B') with check (true)",
    ]
    .iter()
    .map(|q| q.replace(" C", &format!(" {c}")))
    .collect()
}

#[test]
fn a_qualified_collation_in_a_stored_expression_follows_a_rename() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create schema s", ""),
            ("create schema t2", ""),
            ("create collation s.c (provider = icu, locale = 'und')", ""),
        ],
    );
    for q in objects("s.c") {
        check(&mut s, &[(&q, "")]);
    }
    run(&mut s, &reads("s.c"));
    for (alter, at) in [
        ("alter schema s rename to s2", "s2.c"),
        ("alter collation s2.c rename to d", "s2.d"),
        ("alter collation s2.d set schema t2", "t2.d"),
    ] {
        check(&mut s, &[(alter, "")]);
        run(&mut s, &reads(at));
    }
}

/// A bare name binds to what the path found: read under a path that does
/// not reach it, it is the same collation, written with its schema.
#[test]
fn a_bare_collation_in_a_stored_expression_binds_when_made() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create schema s", ""),
            ("create collation s.c (provider = icu, locale = 'und')", ""),
            ("set search_path = s, public", ""),
            (
                "create table public.gt (x text, g boolean generated always as (x collate c > 'B') stored)",
                "",
            ),
            ("create table public.tt (x text)", ""),
            ("create table public.tl (x text)", ""),
            (
                "create function public.tf() returns trigger language plpgsql as $$ begin insert into public.tl values (new.x); return new; end $$",
                "",
            ),
            (
                "create trigger tg after insert on public.tt for each row when (new.x collate c > 'B') execute function public.tf()",
                "",
            ),
        ],
    );
    for q in objects("c") {
        check(&mut s, &[(&q, "")]);
    }
    run(&mut s, &reads("c"));
    let more = |tl: &str| {
        [
            (
                "insert into public.gt values ('a'), ('C') returning x, g",
                String::from("a|f\nC|t"),
            ),
            ("insert into public.tt values ('a'), ('C')", String::new()),
            (
                "select string_agg(x, ',' order by x) from public.tl",
                String::from(tl),
            ),
        ]
    };
    run(&mut s, &more("C"));
    check(&mut s, &[("set search_path = public", "")]);
    run(&mut s, &reads("s.c"));
    run(&mut s, &more("C,C"));
    check(&mut s, &[("alter schema s rename to s2", "")]);
    run(&mut s, &reads("s2.c"));
    run(&mut s, &more("C,C,C"));
}

/// A `.` in a quoted collation name is part of the name, not a schema's
/// end: renaming a schema named like its first part leaves it alone.
#[test]
fn a_schema_rename_leaves_a_dotted_collation_name_alone() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create schema \"en_US\"", ""),
            (
                "create view ev as select 'a' collate \"en_US.utf8\" as a",
                "",
            ),
            (
                "create table et (x text check (x collate \"en_US.utf8\" > ''))",
                "",
            ),
            ("alter schema \"en_US\" rename to x", ""),
            ("select a from ev", "a"),
            ("insert into et values ('a') returning x", "a"),
            (
                "select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'et'::regclass",
                "CHECK (((x COLLATE \"en_US.utf8\") > ''::text))",
            ),
        ],
    );
}

/// What the log replays after a kill, and what a checkpoint keeps, is the
/// collation the path found when each expression was made: a session on
/// the restarted server, under a path that does not reach it, reads and
/// enforces the same one, and a schema renamed after a restart is followed
/// across the next one.
#[test]
fn a_bare_collation_in_a_stored_expression_stays_bound_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(
        &mut s,
        &[
            ("create schema s", ""),
            ("create collation s.c (provider = icu, locale = 'und')", ""),
            ("set search_path = s, public", ""),
        ],
    );
    for q in objects("c") {
        check(&mut s, &[(&q, "")]);
    }
    drop(s);
    let child = across_restarts(&dir, child, |s| run(s, &reads("s.c")));
    check(&mut reconnect(&dir), &[("alter schema s rename to s2", "")]);
    let mut child = across_restarts(&dir, child, |s| run(s, &reads("s2.c")));
    child.kill().unwrap();
    child.wait().unwrap();
}
