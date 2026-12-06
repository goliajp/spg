use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn setup() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE nq (a int, b text)",
        "INSERT INTO nq VALUES (1, 'x'), (2, 'y')",
        "CREATE TABLE nr (a int, c text)",
        "INSERT INTO nr VALUES (10, 'p'), (20, 'q')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

#[test]
fn a_correlated_union_keeps_all_arms() {
    let mut e = setup();
    assert_eq!(
        run(
            &mut e,
            "SELECT q.* FROM nq z, LATERAL (
            SELECT y.c, upper(z.b) u FROM nr y UNION ALL SELECT y.c, 'k' FROM nr y
        ) q ORDER BY c, u COLLATE \"C\""
        ),
        "p|X\np|Y\np|k\np|k\nq|X\nq|Y\nq|k\nq|k"
    );
}

#[test]
fn a_correlated_wildcard_keeps_the_following_column() {
    let mut e = setup();
    assert_eq!(
        run(
            &mut e,
            "SELECT q.* FROM nq z, LATERAL (
            SELECT y.*, upper(z.b) u FROM nr y
        ) q ORDER BY q.a, q.u"
        ),
        "10|p|X\n10|p|Y\n20|q|X\n20|q|Y"
    );
}

#[test]
fn row_constructor_expands_its_input_star() {
    let mut e = setup();
    assert_eq!(
        run(
            &mut e,
            "SELECT q.* FROM nq z, LATERAL (
            SELECT row(y.*) r FROM nr y WHERE z.a > 0
        ) q ORDER BY q.r"
        ),
        "(10,p)\n(10,p)\n(20,q)\n(20,q)"
    );
}

#[test]
fn an_inner_alias_hides_an_outer_alias() {
    let mut e = setup();
    assert_eq!(
        run(
            &mut e,
            "SELECT b.a, q.* FROM nq b CROSS JOIN (SELECT 'X' AS b) z,
            LATERAL (SELECT b.c, z.b FROM nr b WHERE z.b = 'X') q ORDER BY b.a, q.c"
        ),
        "1|p|X\n1|q|X\n2|p|X\n2|q|X"
    );
}

#[test]
fn a_star_includes_a_nested_correlated_derived_column() {
    let mut e = setup();
    assert_eq!(
        run(
            &mut e,
            "SELECT * FROM nq z, LATERAL (
            SELECT * FROM nr, (SELECT z.a AS y) inner_q
        ) q ORDER BY z.a, q.a"
        ),
        "1|x|10|p|1\n1|x|20|q|1\n2|y|10|p|2\n2|y|20|q|2"
    );
}
