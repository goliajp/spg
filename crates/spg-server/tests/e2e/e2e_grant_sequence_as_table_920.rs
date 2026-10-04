//! 9.2.0 — a sequence named where GRANT and REVOKE name tables takes the
//! privileges a sequence can hold, warning about the rest, as on
//! PostgreSQL.
//!
//! `GRANT SELECT ON s9.q`, and any list holding it, was refused as
//! `relation "s9.q" does not exist`. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const ACLS: &str = "SELECT string_agg(relname || ':' || coalesce(relacl::text, '-'), ' ' \
                    ORDER BY relname) FROM pg_class WHERE relname IN ('q', 'pq', 't')";

#[test]
fn a_sequence_in_a_table_grant_takes_what_a_sequence_holds() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE cm",
        "CREATE SCHEMA s9",
        "CREATE SEQUENCE s9.q",
        "CREATE SEQUENCE pq",
        "CREATE TABLE s9.t (a int)",
        "GRANT SELECT ON s9.q TO cm",
        "GRANT SELECT ON pq TO cm",
    ] {
        ok(&mut s, sql);
    }
    // ALL is a sequence's all, said without a warning
    assert_eq!(notices(&mut s, "GRANT ALL ON s9.t, s9.q TO cm"), []);
    let me = one(&mut s, "SELECT current_user");
    for (sql, seq) in [
        ("GRANT INSERT ON s9.q TO cm", "q"),
        ("GRANT INSERT, SELECT ON TABLE pq TO cm", "pq"),
    ] {
        assert_eq!(
            notices(&mut s, sql),
            [(
                format!("sequence \"{seq}\" only supports USAGE, SELECT, and UPDATE privileges"),
                String::new()
            )],
            "{sql}"
        );
    }
    ok(&mut s, "GRANT USAGE ON s9.q TO cm");
    assert_eq!(
        err(&mut s, "GRANT UPDATE (a) ON s9.q TO cm"),
        "42703 column \"a\" of relation \"q\" does not exist"
    );
    assert_eq!(
        one(&mut s, ACLS),
        format!(
            "pq:{{{me}=rwU/{me},cm=r/{me}}} q:{{{me}=rwU/{me},cm=rwU/{me}}} \
             t:{{{me}=arwdDxtm/{me},cm=arwdDxtm/{me}}}"
        )
    );
    ok(&mut s, "REVOKE ALL ON s9.t, s9.q, pq FROM cm");
    assert_eq!(
        one(&mut s, ACLS),
        format!("pq:{{{me}=rwU/{me}}} q:{{{me}=rwU/{me}}} t:{{{me}=arwdDxtm/{me}}}")
    );
    let _ = child.kill();
}
