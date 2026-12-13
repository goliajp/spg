//! 9.2.0 — PL/pgSQL's `FOREACH x [SLICE n] IN ARRAY …` loop, as PostgreSQL
//! 18.6 runs it: every element in row-major order, or each n-dimensional
//! slice, converted to the variable's type; labels for EXIT / CONTINUE; a
//! NULL array, a non-array and an out-of-range slice refused with PG's
//! codes; an undeclared loop variable refused at CREATE. SPG answered a
//! syntax error.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn foreach_walks_an_array() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tw (v int)",
        "CREATE FUNCTION fw(a int[]) RETURNS int LANGUAGE plpgsql AS $$ DECLARE x int; \
         BEGIN FOREACH x IN ARRAY a LOOP INSERT INTO tw VALUES (x); END LOOP; RETURN 1; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (body, want) in [
        (
            "DECLARE x int; s int := 0; BEGIN FOREACH x IN ARRAY ARRAY[1,2,3] LOOP s := s + x; \
             END LOOP; RAISE NOTICE '%', s; END",
            vec!["6"],
        ),
        (
            "DECLARE x int; BEGIN FOREACH x IN ARRAY ARRAY[[1,2],[3,4]] LOOP \
             RAISE NOTICE '%', x; END LOOP; END",
            vec!["1", "2", "3", "4"],
        ),
        (
            "DECLARE x int[]; BEGIN FOREACH x SLICE 1 IN ARRAY ARRAY[[1,2],[3,4]] LOOP \
             RAISE NOTICE '%', x; END LOOP; END",
            vec!["{1,2}", "{3,4}"],
        ),
        (
            "DECLARE x int[]; BEGIN FOREACH x SLICE 2 IN ARRAY ARRAY[[1,2],[3,4]] LOOP \
             RAISE NOTICE '%', x; END LOOP; END",
            vec!["{{1,2},{3,4}}"],
        ),
        (
            "DECLARE x int; BEGIN FOREACH x IN ARRAY '{}'::int[] LOOP RAISE NOTICE '%', x; \
             END LOOP; RAISE NOTICE 'empty'; END",
            vec!["empty"],
        ),
        (
            "DECLARE x text; BEGIN FOREACH x IN ARRAY ARRAY['a',NULL,'c'] LOOP \
             RAISE NOTICE '[%]', x; END LOOP; END",
            vec!["[a]", "[<NULL>]", "[c]"],
        ),
        (
            "DECLARE x int; BEGIN <<lp>> FOREACH x IN ARRAY ARRAY[1,2,3,4] LOOP \
             CONTINUE lp WHEN x = 2; EXIT lp WHEN x = 4; RAISE NOTICE '%', x; END LOOP lp; END",
            vec!["1", "3"],
        ),
        (
            "DECLARE x int := 9; BEGIN FOREACH x IN ARRAY ARRAY[1,2] LOOP END LOOP; \
             RAISE NOTICE '%', x; END",
            vec!["2"],
        ),
        (
            "DECLARE x int; BEGIN FOREACH x IN ARRAY ARRAY['7','8'] LOOP \
             RAISE NOTICE '%', x + 1; END LOOP; END",
            vec!["8", "9"],
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        let msgs = query(&mut s, &sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let notes: Vec<String> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .filter_map(|m| field(&m.body, b'M'))
            .collect();
        assert_eq!(notes, want, "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT fw(ARRAY[3,4])"), "1");
    assert_eq!(
        one(&mut s, "SELECT string_agg(v::text, ',' ORDER BY v) FROM tw"),
        "3,4"
    );
    for (body, code, msg) in [
        (
            "DECLARE x int[]; BEGIN FOREACH x SLICE 3 IN ARRAY ARRAY[[1,2],[3,4]] LOOP END LOOP; END",
            "2202E",
            "slice dimension (3) is out of the valid range 0..2",
        ),
        (
            "DECLARE x int; BEGIN FOREACH x IN ARRAY NULL::int[] LOOP END LOOP; END",
            "22004",
            "FOREACH expression must not be null",
        ),
        (
            "DECLARE x int; BEGIN FOREACH x IN ARRAY 5 LOOP END LOOP; END",
            "42804",
            "FOREACH expression must yield an array, not type integer",
        ),
        (
            "DECLARE x int; BEGIN FOREACH x SLICE 1 IN ARRAY ARRAY[1,2] LOOP END LOOP; END",
            "42804",
            "FOREACH ... SLICE loop variable must be of an array type",
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let context = field(&e.body, b'W').unwrap_or_default();
        assert!(
            context.ends_with("line 1 at FOREACH over array"),
            "{sql}: {context}"
        );
    }
    let sql = "CREATE FUNCTION fz() RETURNS int LANGUAGE plpgsql AS $$ \
               BEGIN FOREACH zz IN ARRAY ARRAY[1] LOOP END LOOP; RETURN 1; END $$";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"));
    let msg = "loop variable of FOREACH must be a known variable or list of variables";
    assert_eq!(field(&e.body, b'M').as_deref(), Some(msg));
    let want = sql.find("zz").unwrap() + 1;
    assert_eq!(field(&e.body, b'P'), Some(want.to_string()));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn foreach_slices_keep_the_trailing_dimensions_and_bounds() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let array = "'[3:4][5:5][6:7]={{{1,2}},{{3,NULL}}}'::int[]";
    for (target, slice, want) in [
        ("int", "", vec!["1", "2", "3", "<NULL>"]),
        ("int[]", "SLICE 1", vec!["[6:7]={1,2}", "[6:7]={3,NULL}"]),
        (
            "int[]",
            "SLICE 2",
            vec!["[5:5][6:7]={{1,2}}", "[5:5][6:7]={{3,NULL}}"],
        ),
        (
            "int[]",
            "SLICE 3",
            vec!["[3:4][5:5][6:7]={{{1,2}},{{3,NULL}}}"],
        ),
    ] {
        let sql = format!(
            "DO $$ DECLARE x {target}; BEGIN FOREACH x {slice} IN ARRAY {array} \
             LOOP RAISE NOTICE '%', x; END LOOP; END $$"
        );
        let msgs = query(&mut s, &sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let notes: Vec<_> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .filter_map(|m| field(&m.body, b'M'))
            .collect();
        assert_eq!(notes, want, "{sql}");
    }
    let msgs = query(
        &mut s,
        "DO $$ DECLARE x int[]; BEGIN FOREACH x SLICE 4 IN ARRAY ARRAY[[[1]]] \
         LOOP END LOOP; END $$",
    );
    let error = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(field(&error.body, b'C').as_deref(), Some("2202E"));
    child.kill().unwrap();
    child.wait().unwrap();
}
