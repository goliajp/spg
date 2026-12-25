//! 9.2.0 — a cursor reads the table it was opened on. One over a single
//! table looked its name up again at each FETCH, so after a changed search
//! path, a rename or a table made again it read another table, without
//! asking a right on it. Expected values are PostgreSQL 18.6's but where a
//! row says otherwise: PostgreSQL refuses to drop a table an open cursor
//! reads (55006) and goes on reading one renamed; here the next FETCH is
//! refused with 42P01.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

type Steps<'a> = &'a [(&'a str, &'a str)];

const OPEN: (&str, &str) = ("DECLARE c CURSOR FOR SELECT w FROM u", "");
const FIRST: (&str, &str) = ("FETCH 1 FROM c", "own-1");
const REST: (&str, &str) = ("FETCH ALL FROM c", "own-2\nown-3");
const MOVED: (&str, &str) = ("SET search_path = public", "");

fn namesakes() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA own",
        "CREATE TABLE own.u (w text)",
        "INSERT INTO own.u VALUES ('own-1'), ('own-2'), ('own-3')",
        "CREATE TABLE public.u (w text)",
        "INSERT INTO public.u VALUES ('public-1'), ('public-2'), ('public-3')",
        "CREATE TABLE own.k (id int PRIMARY KEY, w text)",
        "INSERT INTO own.k VALUES (1, 'a'), (2, 'b')",
        "CREATE ROLE cb_reader",
        "CREATE ROLE cb_other",
        "GRANT USAGE ON SCHEMA own TO cb_reader",
        "GRANT SELECT ON own.u TO cb_reader",
        "REVOKE ALL ON public.u FROM PUBLIC",
        "GRANT USAGE ON SCHEMA public TO cb_reader, cb_other",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

/// Each case in a transaction of its own, `own` before `public`.
fn all(role: &str, cases: &[(&str, Steps<'_>)]) {
    let mut e = namesakes();
    for (name, steps) in cases {
        let role = format!("SET ROLE {role}");
        for sql in ["SET search_path = own, public", &role, "BEGIN"] {
            assert_eq!(run(&mut e, sql), "", "{name}: {sql}");
        }
        for (sql, want) in *steps {
            assert_eq!(run(&mut e, sql), *want, "{name}: {sql}");
        }
        for sql in ["ROLLBACK", "RESET ROLE"] {
            assert_eq!(run(&mut e, sql), "", "{name}: {sql}");
        }
    }
}

#[test]
fn a_changed_path_or_role_leaves_the_cursor_on_its_table() {
    let other = [("RESET ROLE", ""), ("SET ROLE cb_other", "")];
    all(
        "cb_reader",
        &[
            ("path", &[OPEN, FIRST, MOVED, REST]),
            (
                "a condition",
                &[
                    ("DECLARE c CURSOR FOR SELECT w FROM u WHERE w <> 'x'", ""),
                    FIRST,
                    MOVED,
                    REST,
                ],
            ),
            (
                "sorted at the opening",
                &[
                    ("DECLARE c CURSOR FOR SELECT w FROM u ORDER BY w", ""),
                    FIRST,
                    MOVED,
                    REST,
                ],
            ),
            (
                "nothing fetched before",
                &[OPEN, MOVED, ("FETCH ALL FROM c", "own-1\nown-2\nown-3")],
            ),
            (
                "both ways",
                &[
                    ("DECLARE c SCROLL CURSOR FOR SELECT w FROM u", ""),
                    FIRST,
                    MOVED,
                    ("FETCH LAST FROM c", "own-3"),
                    ("FETCH PRIOR FROM c", "own-2"),
                    ("FETCH FIRST FROM c", "own-1"),
                    ("FETCH RELATIVE 1 FROM c", "own-2"),
                    ("FETCH ABSOLUTE 3 FROM c", "own-3"),
                    ("FETCH BACKWARD ALL FROM c", "own-2\nown-1"),
                ],
            ),
            (
                "MOVE",
                &[
                    OPEN,
                    MOVED,
                    ("MOVE 1 FROM c", ""),
                    ("FETCH 1 FROM c", "own-2"),
                ],
            ),
            ("role", &[OPEN, FIRST, other[0], other[1], REST]),
            (
                "role and path",
                &[
                    OPEN,
                    other[0],
                    other[1],
                    MOVED,
                    ("FETCH ALL FROM c", "own-1\nown-2\nown-3"),
                    (
                        "SELECT w FROM u",
                        "ERROR:  42501: permission denied for table u",
                    ),
                ],
            ),
        ],
    );
}

#[test]
fn a_routines_cursor_stays_on_its_table() {
    let mut e = namesakes();
    let body = |declare: &str, body: &str| {
        format!(
            "LANGUAGE plpgsql AS $$DECLARE {declare}; r record; o text := ''; BEGIN {body} \
             RETURN o; END$$"
        )
    };
    let opened = body(
        "c refcursor",
        "OPEN c FOR SELECT w FROM u; FETCH c INTO r; o := r.w; SET LOCAL search_path = public; \
         LOOP FETCH c INTO r; EXIT WHEN NOT FOUND; o := o || ' ' || r.w; END LOOP; CLOSE c;",
    );
    let bound = body(
        "c CURSOR FOR SELECT w FROM u",
        "FOR r IN c LOOP o := o || r.w || ' '; SET LOCAL search_path = public; END LOOP;",
    );
    for (sql, want) in [
        (
            format!("CREATE FUNCTION public.opened() RETURNS text {opened}"),
            "",
        ),
        (
            format!("CREATE FUNCTION public.bound() RETURNS text {bound}"),
            "",
        ),
        ("SET search_path = own, public".into(), ""),
        ("SELECT public.opened()".into(), "own-1 own-2 own-3"),
        ("SELECT public.bound()".into(), "own-1 own-2 own-3 "),
    ] {
        assert_eq!(run(&mut e, &sql), want, "{sql}");
    }
}

/// PostgreSQL closes the cursor at the ROLLBACK (34000).
#[test]
fn a_procedures_rollback_takes_the_table_from_its_cursor() {
    let mut e = namesakes();
    let make = "CREATE TABLE own.sp (w text); INSERT INTO own.sp VALUES";
    let create = format!(
        "CREATE PROCEDURE public.again() LANGUAGE plpgsql AS $$DECLARE c refcursor; r record; \
         BEGIN {make} ('a'); OPEN c FOR SELECT w FROM own.sp; ROLLBACK; {make} ('x'); \
         FETCH c INTO r; RAISE EXCEPTION 'read %', r.w; END$$"
    );
    assert_eq!(run(&mut e, &create), "");
    assert_eq!(
        run(&mut e, "CALL public.again()"),
        "ERROR:  42P01: relation \"sp\" does not exist"
    );
}

#[test]
fn a_schema_written_out_is_the_one_opened() {
    all(
        "NONE",
        &[(
            "public.u behind own.u",
            &[
                ("DECLARE c CURSOR FOR SELECT w FROM public.u", ""),
                ("FETCH 2 FROM c", "public-1\npublic-2"),
                (
                    "UPDATE public.u SET w = 'x' WHERE CURRENT OF c RETURNING w",
                    "x",
                ),
                ("FETCH 1 FROM c", "public-3"),
            ],
        )],
    );
}

const GONE: &str = "ERROR:  42P01: relation \"u\" does not exist";
const NEW: (&str, &str) = ("CREATE TABLE own.u (w text)", "");
const ROWS: (&str, &str) = ("INSERT INTO own.u VALUES ('new-1'), ('new-2')", "");

#[test]
fn a_table_not_there_any_more_is_an_error() {
    let drop = ("DROP TABLE own.u", "");
    let rename = ("ALTER TABLE own.u RENAME TO u_old", "");
    let gone = ("FETCH ALL FROM c", GONE);
    all(
        "NONE",
        &[
            ("dropped", &[OPEN, FIRST, drop, gone]),
            ("made again", &[OPEN, FIRST, drop, NEW, ROWS, gone]),
            ("renamed", &[OPEN, FIRST, rename, gone]),
            ("a namesake", &[OPEN, FIRST, rename, NEW, ROWS, gone]),
            ("MOVE", &[OPEN, drop, NEW, ROWS, ("MOVE 1 FROM c", GONE)]),
            // what was fetched before stays fetched
            (
                "back",
                &[
                    OPEN,
                    ("FETCH 2 FROM c", "own-1\nown-2"),
                    rename,
                    ("FETCH PRIOR FROM c", "own-1"),
                ],
            ),
        ],
    );
}

#[test]
fn the_row_a_cursor_is_on_is_its_tables() {
    let again = [
        ("ALTER TABLE own.k RENAME TO k_old", ""),
        ("CREATE TABLE own.k (id int PRIMARY KEY, w text)", ""),
        ("INSERT INTO own.k VALUES (1, 'new-a'), (2, 'new-b')", ""),
    ];
    let update = "UPDATE own.k SET w = 'x' WHERE CURRENT OF c RETURNING w";
    let kept = ("SELECT w FROM u", "own-1\nown-2\nown-3");
    all(
        "NONE",
        &[
            (
                "path",
                &[
                    OPEN,
                    MOVED,
                    FIRST,
                    (
                        "UPDATE own.u SET w = 'x' WHERE CURRENT OF c RETURNING w",
                        "x",
                    ),
                ],
            ),
            (
                "the table the path reaches now",
                &[
                    OPEN,
                    FIRST,
                    MOVED,
                    (
                        "DELETE FROM u WHERE CURRENT OF c",
                        "ERROR:  24000: cursor \"c\" is not a simply updatable scan of table \"u\"",
                    ),
                ],
            ),
            (
                "a namesake",
                &[
                    ("DECLARE c CURSOR FOR SELECT * FROM own.k", ""),
                    ("FETCH 1 FROM c", "1|a"),
                    again[0],
                    again[1],
                    again[2],
                    (
                        update,
                        "ERROR:  24000: cursor \"c\" is not a simply updatable scan of table \"k\"",
                    ),
                ],
            ),
            (
                "a namesake of a locked one",
                &[
                    ("DECLARE c CURSOR FOR SELECT * FROM own.k FOR UPDATE", ""),
                    ("FETCH 1 FROM c", "1|a"),
                    again[0],
                    again[1],
                    again[2],
                    (
                        update,
                        "ERROR:  24000: cursor \"c\" does not have a FOR UPDATE/SHARE reference \
                         to table \"k\"",
                    ),
                ],
            ),
            ("nothing changed", &[kept]),
        ],
    );
}

/// A rollback gives the next table made the number of one it took back.
/// PostgreSQL closes a cursor opened since the savepoint (34000).
#[test]
fn a_table_a_rollback_took_back_is_not_the_next_one() {
    let make = ("CREATE TABLE own.sp (id int PRIMARY KEY, w text)", "");
    let open = ("DECLARE c CURSOR FOR SELECT w FROM own.sp", "");
    let back = ("ROLLBACK TO s", "");
    all(
        "NONE",
        &[
            (
                "FETCH",
                &[
                    ("SAVEPOINT s", ""),
                    make,
                    ("INSERT INTO own.sp VALUES (1, 'a'), (2, 'b')", ""),
                    open,
                    back,
                    make,
                    ("INSERT INTO own.sp VALUES (1, 'x'), (2, 'y')", ""),
                    (
                        "FETCH ALL FROM c",
                        "ERROR:  42P01: relation \"sp\" does not exist",
                    ),
                ],
            ),
            (
                "the row it is on",
                &[
                    ("SAVEPOINT s", ""),
                    make,
                    ("INSERT INTO own.sp VALUES (1, 'a'), (2, 'b')", ""),
                    open,
                    ("FETCH 1 FROM c", "a"),
                    back,
                    make,
                    ("INSERT INTO own.sp VALUES (1, 'x'), (2, 'y')", ""),
                    (
                        "DELETE FROM own.sp WHERE CURRENT OF c RETURNING w",
                        "ERROR:  24000: cursor \"c\" is not a simply updatable scan of table \"sp\"",
                    ),
                ],
            ),
            // one opened before it reads on
            (
                "older",
                &[
                    OPEN,
                    FIRST,
                    ("SAVEPOINT s", ""),
                    ("DROP TABLE own.u", ""),
                    make,
                    back,
                    REST,
                ],
            ),
        ],
    );
}

/// A statement the log holds succeeded when it first ran, so a motion of it
/// is no error when it runs again, whatever it reads now.
#[test]
fn a_statement_run_from_the_log_does_not_fail_by_its_cursor() {
    let body = "DO $$DECLARE x refcursor; r record; BEGIN OPEN x FOR SELECT w FROM own.u; \
                ALTER TABLE own.u RENAME TO u_old; FETCH x INTO r; INSERT INTO own.k VALUES (3, 'k'); \
                END$$";
    let on_it = "DO $$DECLARE x refcursor := 'c'; r record; BEGIN \
                 UPDATE own.u SET w = 'x' WHERE CURRENT OF x; INSERT INTO own.k VALUES (4, 'k'); \
                 END$$";
    let zero = "DECLARE c CURSOR FOR SELECT 1 / (id - id) FROM own.k";
    let not_there = "ERROR:  42P01: relation \"u\" does not exist";
    let cases: [(&str, Steps<'_>, &str, &str); 3] = [
        ("its own cursor", &[], body, not_there),
        (
            "WHERE CURRENT OF",
            &[
                OPEN,
                ("MOVE 1 FROM c", ""),
                ("ALTER TABLE own.u RENAME TO u_old", ""),
                NEW,
            ],
            on_it,
            "ERROR:  24000: cursor \"c\" is not a simply updatable scan of table \"u\"",
        ),
        (
            "an expression",
            &[(zero, "")],
            "MOVE 1 FROM c",
            "ERROR:  22012: division by zero",
        ),
    ];
    for (name, before, sql, live) in cases {
        for replayed in [false, true] {
            let mut e = namesakes();
            for (sql, want) in [("SET search_path = own, public", ""), ("BEGIN", "")]
                .iter()
                .chain(before)
            {
                assert_eq!(run(&mut e, sql), *want, "{name}: {sql}");
            }
            let got = if replayed {
                spg_engine::replaying_committed(|| run(&mut e, sql))
            } else {
                run(&mut e, sql)
            };
            assert_eq!(got, if replayed { "" } else { live }, "{name}");
        }
    }
}
