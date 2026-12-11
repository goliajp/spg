//! Two FROM items of one level reached by one name are refused at Parse,
//! over the simple and the extended protocol, with no position, as
//! PostgreSQL 18.6 refuses them (42712); a relation that does not exist,
//! met before the second name, is refused first with its own position.
//! An autocommit SELECT over the simple protocol takes the read-only
//! entry and its parse cache, and a named statement is bound again under
//! the search path of its Bind. A MERGE whose target and source share a
//! name is refused at Parse with its DETAIL.

use std::net::TcpStream;

use crate::e2e_error_position_900::{PgMessage, field, query, read_until_ready, run, send_msg};
use crate::e2e_error_position_gaps_920::{Case, differences, server};

#[test]
fn a_from_name_given_twice_has_no_position() {
    let t = "table name \"t\" specified more than once";
    let x = "table name \"x\" specified more than once";
    let cases: [Case<'_>; 4] = [
        ("SELECT * FROM t, t", &[], &[], "42712", t, None),
        ("SELECT * FROM t2 x, t x", &[], &[], "42712", x, None),
        ("DELETE FROM t USING t", &[], &[], "42712", t, None),
        (
            "SELECT count(*) FROM t, t2 x WHERE x.id = $1",
            &["1"],
            &[23],
            "ok",
            "",
            None,
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// A rule action's top-level FROM shares one name space with new and old.
#[test]
fn a_rule_action_from_item_named_new_or_old_has_no_position() {
    let new = "table name \"new\" specified more than once";
    let old = "table name \"old\" specified more than once";
    let cases: [Case<'_>; 3] = [
        (
            "CREATE RULE r0 AS ON INSERT TO t DO ALSO SELECT 1 FROM t2 new",
            &[],
            &[],
            "42712",
            new,
            None,
        ),
        (
            "CREATE RULE r1 AS ON UPDATE TO t DO ALSO SELECT 1 FROM t2 old",
            &[],
            &[],
            "42712",
            old,
            None,
        ),
        (
            "CREATE RULE r2 AS ON INSERT TO t DO ALSO SELECT 1 FROM t2 n",
            &[],
            &[],
            "ok",
            "",
            None,
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// PostgreSQL 18.6 refuses the relation it meets first, at its name.
#[test]
fn a_missing_relation_before_the_second_name_is_refused_first() {
    let nosuch = "relation \"nosuch\" does not exist";
    let cases: [Case<'_>; 4] = [
        (
            "SELECT * FROM nosuch, t, t",
            &[],
            &[],
            "42P01",
            nosuch,
            Some(15),
        ),
        (
            "SELECT * FROM t, nosuch, t",
            &[],
            &[],
            "42P01",
            nosuch,
            Some(18),
        ),
        (
            "UPDATE nosuch SET n = 1 FROM t2, t2",
            &[],
            &[],
            "42P01",
            nosuch,
            Some(8),
        ),
        (
            "DELETE FROM nosuch USING t2, t2",
            &[],
            &[],
            "42P01",
            nosuch,
            Some(13),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// The first error's SQLSTATE and message, or `ok`.
fn answer(msgs: &[PgMessage]) -> String {
    msgs.iter().find(|m| m.ty == b'E').map_or_else(
        || "ok".to_string(),
        |e| {
            let code = field(&e.body, b'C').unwrap_or_default();
            format!("{code}: {}", field(&e.body, b'M').unwrap_or_default())
        },
    )
}

const DUP_T: &str = "42712: table name \"t\" specified more than once";

/// Outside a transaction block a SELECT over the simple protocol takes the
/// read-only entry; sent again it is a hit of the connection's parse cache.
#[test]
fn an_autocommit_simple_select_is_refused() {
    let (_guard, mut s) = server();
    for _ in 0..2 {
        assert_eq!(answer(&query(&mut s, "SELECT * FROM t, t")), DUP_T);
    }
    run(&mut s, "CREATE SCHEMA s2");
    run(&mut s, "CREATE TABLE s2.t (id int)");
    let sql = "SELECT count(*) FROM t, s2.t";
    for (path, want) in [
        ("public, s2", "ok"),
        ("public, s2", "ok"),
        ("s2, public", DUP_T),
        ("public, s2", "ok"),
    ] {
        run(&mut s, &format!("SET search_path = {path}"));
        assert_eq!(answer(&query(&mut s, sql)), want, "{path}");
    }
}

/// Parse of the named statement `name`, then Sync.
fn parse_named(s: &mut TcpStream, name: &str, sql: &str) -> Vec<PgMessage> {
    let mut body = format!("{name}\0{sql}\0").into_bytes();
    body.extend_from_slice(&0u16.to_be_bytes());
    send_msg(s, b'P', &body);
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

/// Bind and Execute of the named statement `name`, then Sync.
fn bind_named(s: &mut TcpStream, name: &str) -> Vec<PgMessage> {
    let mut bind = format!("\0{name}\0").into_bytes();
    bind.extend_from_slice(b"\0\0\0\0\0\0");
    send_msg(s, b'B', &bind);
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

/// A statement parsed where `t` and `s2.t` are two relations is refused
/// at Bind once the path makes them one.
#[test]
fn a_named_statement_is_bound_under_the_path_of_its_bind() {
    let (_guard, mut s) = server();
    run(&mut s, "CREATE SCHEMA s2");
    run(&mut s, "CREATE TABLE s2.t (id int)");
    run(&mut s, "SET search_path = public, s2");
    let named = [
        ("q", "SELECT count(*) FROM t, s2.t"),
        ("d", "DELETE FROM t USING s2.t WHERE false"),
    ];
    for (name, sql) in named {
        assert_eq!(answer(&parse_named(&mut s, name, sql)), "ok", "{sql}");
        assert_eq!(answer(&bind_named(&mut s, name)), "ok", "{sql}");
    }
    run(&mut s, "SET search_path = s2, public");
    for (name, sql) in named {
        assert_eq!(answer(&bind_named(&mut s, name)), DUP_T, "{sql}");
    }
}

/// The error's `SQLSTATE @position: message | DETAIL`, or `ok`.
fn detailed(msgs: &[PgMessage]) -> String {
    msgs.iter().find(|m| m.ty == b'E').map_or_else(
        || "ok".to_string(),
        |e| {
            let f = |c| field(&e.body, c);
            let (code, msg) = (f(b'C').unwrap_or_default(), f(b'M').unwrap_or_default());
            format!("{code} @{:?}: {msg} | {:?}", f(b'P'), f(b'D'))
        },
    )
}

/// A MERGE whose target and source are reached by one name is refused at
/// Parse with PostgreSQL 18.6's DETAIL and no position, over either
/// protocol and through PREPARE.
#[test]
fn a_merge_target_and_source_of_one_name_is_refused_with_its_detail() {
    let (_guard, mut s) = server();
    let clash = |name: &str| {
        format!(
            "42712 @None: name \"{name}\" specified more than once | \
             Some(\"The name is used both as MERGE target table and data source.\")"
        )
    };
    let cases = [
        (
            "MERGE INTO t USING t ON true WHEN MATCHED THEN DO NOTHING",
            clash("t"),
        ),
        (
            "MERGE INTO t USING public.t ON true WHEN MATCHED THEN DO NOTHING",
            clash("t"),
        ),
        (
            "MERGE INTO t x USING t2 x ON true WHEN MATCHED THEN DO NOTHING",
            clash("x"),
        ),
        (
            "MERGE INTO t x USING t ON true WHEN MATCHED THEN DO NOTHING",
            "ok".to_string(),
        ),
    ];
    for (i, (sql, want)) in cases.iter().enumerate() {
        assert_eq!(&detailed(&query(&mut s, sql)), want, "simple {sql}");
        let name = format!("m{i}");
        let parsed = detailed(&parse_named(&mut s, &name, sql));
        assert_eq!(&parsed, want, "Parse {sql}");
        if want == "ok" {
            assert_eq!(detailed(&bind_named(&mut s, &name)), "ok", "Bind {sql}");
        }
        let prepare = format!("PREPARE pm AS {sql}");
        assert_eq!(&detailed(&query(&mut s, &prepare)), want, "{prepare}");
        if want == "ok" {
            assert_eq!(
                detailed(&query(&mut s, "EXECUTE pm")),
                "ok",
                "EXECUTE {sql}"
            );
            run(&mut s, "DEALLOCATE pm");
        }
    }
}

/// A target written in `public` is only `public`'s relation: a temp table
/// of its name does not answer it, and the refusal names it as written.
/// An unaliased subquery source is named `unnamed_subquery`.
#[test]
fn a_public_target_is_public_s_and_a_subquery_source_is_unnamed_subquery() {
    let (_guard, mut s) = server();
    run(&mut s, "CREATE TEMP TABLE tmpo (x int)");
    run(&mut s, "CREATE TABLE unnamed_subquery (x int)");
    let missing = |name: &str, at: u32| {
        format!("42P01 @Some(\"{at}\"): relation \"{name}\" does not exist | None")
    };
    let dup_t = "42712 @None: table name \"t\" specified more than once | None".to_string();
    let cases = [
        (
            "DELETE FROM public.tmpo USING t, t",
            missing("public.tmpo", 13),
        ),
        (
            "DELETE FROM public.nosuch USING t, t",
            missing("public.nosuch", 13),
        ),
        (
            "MERGE INTO public.nosuch USING t nosuch ON true WHEN MATCHED THEN DO NOTHING",
            missing("public.nosuch", 12),
        ),
        ("DELETE FROM public.t2 USING t, t", dup_t.clone()),
        ("DELETE FROM tmpo USING t, t", dup_t),
        (
            "MERGE INTO unnamed_subquery USING (SELECT 1) ON true WHEN MATCHED THEN DO NOTHING",
            "42712 @None: name \"unnamed_subquery\" specified more than once | \
             Some(\"The name is used both as MERGE target table and data source.\")"
                .to_string(),
        ),
    ];
    for (i, (sql, want)) in cases.iter().enumerate() {
        assert_eq!(&detailed(&query(&mut s, sql)), want, "simple {sql}");
        let parsed = detailed(&parse_named(&mut s, &format!("p{i}"), sql));
        assert_eq!(&parsed, want, "Parse {sql}");
    }
}
