//! A role's oid. It is given when the role is made and kept: `pg_roles`,
//! `regrole` and every owner column name a role by it, and a number that
//! moved when another role was dropped pointed them at someone else.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use super::{UserDeserializeError, UserStore, take};

/// The bootstrap superuser reads as this; a role made takes a number above.
const BOOTSTRAP_OID: u32 = 10;

/// v7: v6 followed by the store's next number and each role's, in name order.
pub(super) const ROLE_OIDS_FORMAT_MARKER: u8 = 0xfa;

impl UserStore {
    /// The number for a role being made.
    pub(super) fn take_oid(&mut self) -> u32 {
        let oid = self.next_oid.max(BOOTSTRAP_OID + 1);
        self.next_oid = oid + 1;
        oid
    }

    /// A store from a layout that kept no numbers: number its roles as they
    /// were numbered then, by their place in name order.
    pub(super) fn number_by_position(&mut self) {
        for rec in self.users.values_mut() {
            rec.oid = self.next_oid.max(BOOTSTRAP_OID + 1);
            self.next_oid = rec.oid + 1;
        }
    }

    pub(super) fn write_oids(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.next_oid.to_le_bytes());
        for rec in self.users.values() {
            out.extend_from_slice(&rec.oid.to_le_bytes());
        }
    }

    pub(super) fn read_oids(
        &mut self,
        buf: &[u8],
        p: &mut usize,
    ) -> Result<(), UserDeserializeError> {
        let mut word = || -> Result<u32, UserDeserializeError> {
            Ok(u32::from_le_bytes(take(p, 4, buf)?.try_into().unwrap()))
        };
        self.next_oid = word()?;
        for rec in self.users.values_mut() {
            rec.oid = word()?;
        }
        Ok(())
    }

    /// After a merge: a role this transaction made that has the number of
    /// one another transaction made meanwhile takes a new one.
    pub(super) fn renumber_clashes(&mut self, start: &UserStore, theirs: &UserStore) {
        self.next_oid = self.next_oid.max(theirs.next_oid);
        let taken: BTreeSet<u32> = theirs.users.values().map(|r| r.oid).collect();
        let clashing: Vec<String> = self
            .users
            .iter()
            .filter(|(n, r)| !start.users.contains_key(*n) && !theirs.users.contains_key(*n))
            .filter(|(_, r)| taken.contains(&r.oid))
            .map(|(n, _)| n.clone())
            .collect();
        for n in clashing {
            let oid = self.take_oid();
            if let Some(r) = self.users.get_mut(&n) {
                r.oid = oid;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Role, UserStore, deserialize_users, serialize_users};

    fn store(names: &[&str]) -> UserStore {
        let mut s = UserStore::new();
        for n in names {
            s.create(n, "pw", Role::ReadWrite, [7; super::super::SALT_LEN])
                .unwrap();
        }
        s
    }

    #[test]
    fn a_role_keeps_its_oid_through_a_drop_and_a_snapshot() {
        let mut s = store(&["a", "b", "c"]);
        let c = s.get("c").unwrap().oid;
        s.drop("b").unwrap();
        let back = deserialize_users(&serialize_users(&s)).unwrap();
        assert_eq!(back.get("c").unwrap().oid, c);
        let mut back = back;
        back.create("d", "pw", Role::ReadWrite, [7; super::super::SALT_LEN])
            .unwrap();
        assert!(back.get("d").unwrap().oid > c);
    }

    /// A layout from before role oids numbers them as they read then.
    #[test]
    fn an_older_snapshot_keeps_the_numbers_it_was_read_with() {
        let s = store(&["a", "b", "c"]);
        let mut old = serialize_users(&s);
        old[0] = 0xfb;
        old.truncate(old.len() - 4 * 4 - 3 * 13 - 4);
        let back = deserialize_users(&old).unwrap();
        let oids: alloc::vec::Vec<u32> = back.users.values().map(|r| r.oid).collect();
        assert_eq!(oids, [11, 12, 13]);
    }
}
