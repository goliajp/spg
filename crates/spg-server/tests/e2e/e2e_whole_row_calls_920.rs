//! 9.2.0 — a FROM item's whole row given where it does not fit. A
//! multi-argument built-in was not judged (`string_agg(b, ',')` failed at
//! run time with SPG's own words); a subquery's call over an outer row
//! named it `unknown`; a grouped query reading a whole row outside an
//! aggregate said `column "b" does not exist`. Each is PostgreSQL 18.6's
//! refusal now, at the place PostgreSQL points to.

use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn a_whole_row_where_it_does_not_fit_is_refused_as_postgresql_refuses_it() {
    let dir = crate::common::tmp_base().join(format!("spg-e2e-wrc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = crate::common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE fa (x int, y text)");
    run(&mut s, "INSERT INTO fa VALUES (1, 'p')");
    for (sql, code, msg, needle) in [
        (
            "SELECT string_agg(b, ',') FROM fa b",
            "42883",
            "function string_agg(fa, unknown) does not exist",
            "string_agg",
        ),
        (
            "SELECT (SELECT nosuch(b)) FROM fa b",
            "42883",
            "function nosuch(fa) does not exist",
            "nosuch",
        ),
        (
            "SELECT * FROM fa b, LATERAL (SELECT nosuch(b)) s",
            "42883",
            "function nosuch(fa) does not exist",
            "nosuch",
        ),
        (
            "SELECT count(b), to_json(b) FROM fa b",
            "42803",
            "column \"b.*\" must appear in the GROUP BY clause or be used in an aggregate function",
            "b) FROM",
        ),
    ] {
        let (c, m, p) = refused(&mut s, sql);
        assert_eq!((c.as_str(), m.as_str()), (code, msg), "{sql}");
        assert_eq!(p, Some(at(sql, needle)), "{sql}");
    }
    // a built-in taking a row there takes it
    for sql in [
        "SELECT concat(b, 'x'), format('%s-%s', b, 1), json_build_object('k', b) FROM fa b",
        "SELECT count(*) FROM fa b GROUP BY b",
    ] {
        run(&mut s, sql);
    }
    std::fs::remove_dir_all(&dir).ok();
}
