//! 9.2.0 — `cidr[]`, `macaddr[]`, `macaddr8[]`, `bit(n)[]` and
//! `bit varying[]` columns and casts.
//!
//! Each was refused at CREATE TABLE (`Cidr[] not yet supported`) or as a
//! cast (`type "cidr_array" does not exist`). Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn network_and_bit_arrays_store_and_read_back() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE na (c cidr[], m macaddr[], b bit(3)[], vb varbit[], m8 macaddr8[], i inet[])",
        "INSERT INTO na VALUES ('{10.0.0.0/8,192.168.1.0/24}', '{08:00:2b:01:02:03}', \
         '{101,010}', '{1,10101}', '{08:00:2b:01:02:03:04:05}', '{10.1.2.3}')",
    ] {
        ok(&mut s, sql);
    }
    // 22026 string_data_length_mismatch, for an element as for a scalar
    ok(&mut s, "CREATE TABLE nbs (s bit(3))");
    for sql in [
        "INSERT INTO na (b) VALUES ('{1111}')",
        "INSERT INTO nbs VALUES ('1010')",
    ] {
        let want = "22026 bit string length 4 does not match type bit(3)";
        assert_eq!(err(&mut s, sql), want);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT '{10.0.0.0/8}'::cidr[], '{08:00:2b:01:02:03}'::macaddr[], '{11}'::bit(2)[]"
        ),
        ["{10.0.0.0/8}|{08:00:2b:01:02:03}|{11}"]
    );
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT c, m, b, vb, m8, i FROM na",
                vec![
                    "{10.0.0.0/8,192.168.1.0/24}|{08:00:2b:01:02:03}|{101,010}|{1,10101}|{08:00:2b:01:02:03:04:05}|{10.1.2.3}",
                ],
            ),
            (
                "SELECT c[2], pg_typeof(c), pg_typeof(m[1]) FROM na",
                vec!["192.168.1.0/24|cidr[]|macaddr"],
            ),
            ("SELECT array_length(c, 1) FROM na", vec!["2"]),
            (
                "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
                 WHERE attrelid = 'na'::regclass AND attnum > 0 ORDER BY attnum",
                vec![
                    "cidr[]",
                    "macaddr[]",
                    "bit(3)[]",
                    "bit varying[]",
                    "macaddr8[]",
                    "inet[]",
                ],
            ),
        ] {
            assert_eq!(ok(s, sql), want, "{sql}");
        }
    });
    let mut s = reconnect(&dir);
    let e = err(&mut s, "INSERT INTO na (c) VALUES ('{10.0.0.1/8}')");
    assert!(e.contains("invalid cidr value"), "{e}");
    for sql in [
        "CREATE TABLE nb (m macaddr[], v3 varbit(3)[])",
        "INSERT INTO nb (m) VALUES ('{08:00:2b:01:02:04}'), ('{08:00:2b:01:02:03}')",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "INSERT INTO nb (v3) VALUES ('{1111}')");
    assert!(
        e.contains("bit string too long for type bit varying(3)"),
        "{e}"
    );
    for (sql, want) in [
        (
            "SELECT m FROM nb ORDER BY m",
            vec!["{08:00:2b:01:02:03}", "{08:00:2b:01:02:04}"],
        ),
        ("SELECT '{101}'::bit(2)[]", vec!["{10}"]),
        (
            "SELECT pg_typeof(ARRAY['10.0.0.0/8'::cidr]), ARRAY['10.0.0.0/8'::cidr]",
            vec!["cidr[]|{10.0.0.0/8}"],
        ),
        (
            "SELECT pg_typeof(ARRAY['08:00:2b:01:02:03'::macaddr]), \
             pg_typeof(ARRAY['08:00:2b:01:02:03:04:05'::macaddr8])",
            vec!["macaddr[]|macaddr8[]"],
        ),
        (
            "SELECT data_type, udt_name FROM information_schema.columns \
             WHERE table_name = 'nb' ORDER BY ordinal_position",
            vec!["ARRAY|_macaddr", "ARRAY|_varbit"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
