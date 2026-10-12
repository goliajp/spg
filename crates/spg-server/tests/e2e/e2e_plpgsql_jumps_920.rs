//! 9.2.0 — an EXIT or CONTINUE that no loop or label around it answers
//! is refused before the body runs, with 42601 at it, as PostgreSQL 18.6
//! compiles a body: EXIT outside a loop without a label, CONTINUE outside
//! a loop, a label no enclosing block or loop has, CONTINUE naming a
//! block's label. EXIT naming its block's label leaves that block. SPG ran
//! such a body.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_jump_needs_a_loop_or_label() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let outside = "EXIT cannot be used outside a loop, unless it has a label";
    let cont = "CONTINUE cannot be used outside a loop";
    for (sql, msg, at) in [
        ("DO $$ BEGIN EXIT WHEN true; END $$", outside, "EXIT"),
        ("DO $$ BEGIN CONTINUE; END $$", cont, "CONTINUE"),
        (
            "DO $$ BEGIN IF true THEN EXIT; END IF; END $$",
            outside,
            "EXIT",
        ),
        (
            "DO $$ BEGIN BEGIN EXCEPTION WHEN others THEN EXIT; END; END $$",
            outside,
            "EXIT",
        ),
        (
            "DO $$ BEGIN LOOP EXIT; END LOOP; EXIT; END $$",
            outside,
            "EXIT; END $$",
        ),
        (
            "DO $$ <<b>> BEGIN CONTINUE b; END $$",
            "block label \"b\" cannot be used in CONTINUE",
            "b; END",
        ),
        (
            "DO $$ BEGIN EXIT nosuch; END $$",
            "there is no label \"nosuch\" attached to any block or loop enclosing this statement",
            "nosuch",
        ),
        (
            "CREATE FUNCTION fx() RETURNS int LANGUAGE plpgsql AS $$ BEGIN EXIT; RETURN 1; END $$",
            outside,
            "EXIT",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let want = sql.find(at).unwrap() + 1;
        assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
    }
    for sql in [
        "DO $$ <<b>> BEGIN EXIT b; RAISE EXCEPTION 'not here'; END $$",
        "DO $$ BEGIN LOOP BEGIN EXIT; END; END LOOP; END $$",
        "DO $$ BEGIN FOR i IN 1..2 LOOP CONTINUE; END LOOP; END $$",
        "DO $$ BEGIN <<l>> FOR i IN 1..2 LOOP BEGIN CONTINUE l; END; END LOOP; END $$",
    ] {
        ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
