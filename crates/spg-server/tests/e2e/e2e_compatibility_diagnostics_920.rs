use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn match_full_reports_the_constraint_and_mixed_null_detail() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    for sql in [
        "CREATE SCHEMA diagnostic",
        "CREATE TABLE diagnostic.p (a int, b int, PRIMARY KEY (a,b))",
        "INSERT INTO diagnostic.p VALUES (1,2)",
        "CREATE TABLE diagnostic.c (a int, b int, CONSTRAINT match_both FOREIGN KEY (a,b) \
         REFERENCES diagnostic.p (a,b) MATCH FULL)",
        "INSERT INTO diagnostic.c VALUES (1,2), (NULL,NULL)",
    ] {
        ok(&mut client, sql);
    }

    for sql in [
        "INSERT INTO diagnostic.c VALUES (1,NULL)",
        "UPDATE diagnostic.c SET a = NULL WHERE b = 2",
    ] {
        let messages = query(&mut client, sql);
        let error = messages.iter().find(|message| message.ty == b'E').unwrap();
        for (code, expected) in [
            (b'C', "23503"),
            (
                b'M',
                "insert or update on table \"c\" violates foreign key constraint \"match_both\"",
            ),
            (
                b'D',
                "MATCH FULL does not allow mixing of null and nonnull key values.",
            ),
            (b's', "diagnostic"),
            (b't', "c"),
            (b'n', "match_both"),
        ] {
            assert_eq!(field(&error.body, code).as_deref(), Some(expected), "{sql}");
        }
    }
    assert_eq!(ok(&mut client, "SELECT count(*) FROM diagnostic.c"), ["2"]);
}
