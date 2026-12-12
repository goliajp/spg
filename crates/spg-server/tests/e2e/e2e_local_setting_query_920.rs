//! A local setting made outside a transaction block lasts until the end of
//! the simple-protocol Query message that made it, not the end of the
//! statement: `SET LOCAL`, `set_config(…, true)` and a DO body's
//! `SET LOCAL` are all seen by later statements in the same message and
//! gone in the next one, also when the message ends in an error.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const READ: &str = "select current_setting('my.x')";

#[test]
fn local_settings_last_until_the_query_message_ends() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "set my.x = '0'");

    let got = ok(
        &mut s,
        "set local my.x = 'q0'; select current_setting('my.x')",
    );
    assert_eq!(got, ["q0"]);
    assert_eq!(ok(&mut s, READ), ["0"]);

    let got = ok(
        &mut s,
        "select set_config('my.x','q1',true); select current_setting('my.x')",
    );
    assert_eq!(got, ["q1", "q1"]);
    assert_eq!(ok(&mut s, READ), ["0"]);

    let got = ok(
        &mut s,
        "do $$begin set local my.x = 'q2'; end$$; select current_setting('my.x')",
    );
    assert_eq!(got, ["q2"]);
    assert_eq!(ok(&mut s, READ), ["0"]);

    let e = err(
        &mut s,
        "do $$begin set local my.x = 'q3'; end$$; select 1/0",
    );
    assert!(e.starts_with("22012 division by zero"), "{e}");
    assert_eq!(ok(&mut s, READ), ["0"]);

    ok(
        &mut s,
        "create procedure p_c() language plpgsql as \
         $$begin perform set_config('my.x','p1',true); commit; end$$",
    );
    let e = err(&mut s, "call p_c(); select current_setting('my.x')");
    assert!(
        e.starts_with("2D000 invalid transaction termination"),
        "{e}"
    );
    assert_eq!(ok(&mut s, READ), ["0"]);

    let got = ok(
        &mut s,
        "begin; set local my.x = 'q5'; commit; select current_setting('my.x'); \
         do $$begin set local my.x = 'q6'; end$$; select current_setting('my.x')",
    );
    assert_eq!(got, ["0", "q6"]);
    assert_eq!(ok(&mut s, READ), ["0"]);
}
