//! 9.2.0 — a column default of a type whose values have no tag of their
//! own (bit, network, xml, `"char"`, geometry, multirange, arrays of
//! these) survives a checkpoint. Writing the catalog panicked on such a
//! default, so every CHECKPOINT after creating one dropped the session
//! and nothing was checkpointed. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn defaults_without_a_tag_survive_a_checkpoint() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE cd (a varbit DEFAULT '101', b inet DEFAULT '10.0.0.1', \
         c xml DEFAULT '<a/>', d \"char\" DEFAULT 'x', e bit(3) DEFAULT B'101', \
         f cidr DEFAULT '10.0.0.0/8', g macaddr DEFAULT '08:00:2b:01:02:03', \
         h real[] DEFAULT '{1.5}', i point DEFAULT '(1,2)', \
         j int4multirange DEFAULT '{[1,3)}', k inet[] DEFAULT '{10.0.0.1}', \
         l xml[] DEFAULT '{<a/>}', n int)",
    );
    ok(&mut s, "CHECKPOINT");
    let want = "101|10.0.0.1/32|<a/>|x|101|10.0.0.0/8|08:00:2b:01:02:03|{1.5}|(1,2)|{[1,3)}|{10.0.0.1}|{<a/>}";
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "INSERT INTO cd (n) VALUES (1)");
        assert_eq!(
            one(
                s,
                "SELECT a::text, b::text, c::text, d::text, e::text, f::text, g::text, \
                 h::text, i::text, j::text, k::text, l::text FROM cd LIMIT 1"
            ),
            want
        );
    });
    let _ = child.kill();
    let _ = child.wait();
}
