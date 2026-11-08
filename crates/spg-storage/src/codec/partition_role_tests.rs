//! A HASH child's placement survives the round trip: tag 5 is a child
//! placed by FNV-1a before 9.2, tag 7 one placed by PostgreSQL's hash.

use alloc::string::String;
use alloc::vec::Vec;

use super::{Cursor, read_partition_role, write_partition_role};
use crate::PartitionRole;

fn hash_child(pg_placed: bool) -> PartitionRole {
    PartitionRole::Hash {
        parent_name: String::from("p"),
        modulus: 3,
        remainder: 1,
        pg_placed,
    }
}

#[test]
fn a_hash_childs_placement_round_trips_under_its_own_tag() {
    for (pg_placed, tag) in [(false, 5u8), (true, 7)] {
        let mut out = Vec::new();
        write_partition_role(&mut out, Some(&hash_child(pg_placed)));
        assert_eq!(out[0], tag);
        let back = read_partition_role(&mut Cursor::new(&out)).unwrap();
        assert_eq!(back, Some(hash_child(pg_placed)));
    }
}
