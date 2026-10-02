//! The role attributes past LOGIN, INHERIT and SUPERUSER: CREATEDB,
//! CREATEROLE, REPLICATION, BYPASSRLS, CONNECTION LIMIT and VALID UNTIL.
//! Like every attribute, none of them flows through membership.

use alloc::vec::Vec;

use super::{UserDeserializeError, UserStore, take};

/// v8: v7 followed by each role's attributes, in name order.
pub(super) const ROLE_FLAGS_FORMAT_MARKER: u8 = 0xf9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleFlags {
    pub createdb: bool,
    pub createrole: bool,
    pub replication: bool,
    pub bypassrls: bool,
    /// -1 is no limit.
    pub conn_limit: i32,
    /// Microseconds since the Unix epoch; `i64::MAX` is `infinity`.
    pub valid_until: Option<i64>,
}

impl RoleFlags {
    pub const NONE: Self = Self {
        createdb: false,
        createrole: false,
        replication: false,
        bypassrls: false,
        conn_limit: -1,
        valid_until: None,
    };

    /// The bootstrap superuser's.
    pub const ALL: Self = Self {
        createdb: true,
        createrole: true,
        replication: true,
        bypassrls: true,
        ..Self::NONE
    };
}

impl UserStore {
    pub fn set_flags(&mut self, name: &str, flags: RoleFlags) {
        if let Some(r) = self.users.get_mut(name) {
            r.flags = flags;
        }
    }

    /// A layout that kept none of these read them as SPG reported them
    /// then: all true for a superuser, false for anyone else.
    pub(super) fn flags_from_superuser(&mut self) {
        for rec in self.users.values_mut() {
            rec.flags = if rec.superuser {
                RoleFlags::ALL
            } else {
                RoleFlags::NONE
            };
        }
    }

    pub(super) fn write_flags(&self, out: &mut Vec<u8>) {
        for rec in self.users.values() {
            let f = rec.flags;
            out.push(
                u8::from(f.createdb)
                    | u8::from(f.createrole) << 1
                    | u8::from(f.replication) << 2
                    | u8::from(f.bypassrls) << 3
                    | u8::from(f.valid_until.is_some()) << 4,
            );
            out.extend_from_slice(&f.conn_limit.to_le_bytes());
            out.extend_from_slice(&f.valid_until.unwrap_or(0).to_le_bytes());
        }
    }

    pub(super) fn read_flags(
        &mut self,
        buf: &[u8],
        p: &mut usize,
    ) -> Result<(), UserDeserializeError> {
        for rec in self.users.values_mut() {
            let bits = take(p, 1, buf)?[0];
            let conn_limit = i32::from_le_bytes(take(p, 4, buf)?.try_into().unwrap());
            let until = i64::from_le_bytes(take(p, 8, buf)?.try_into().unwrap());
            rec.flags = RoleFlags {
                createdb: bits & 1 != 0,
                createrole: bits & 2 != 0,
                replication: bits & 4 != 0,
                bypassrls: bits & 8 != 0,
                conn_limit,
                valid_until: (bits & 16 != 0).then_some(until),
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Role, SALT_LEN, UserStore, deserialize_users, serialize_users};
    use super::RoleFlags;

    #[test]
    fn the_attributes_survive_a_snapshot_and_an_older_one_reads_as_before() {
        let mut s = UserStore::new();
        for n in ["a", "b"] {
            s.create(n, "pw", Role::None, [7; SALT_LEN]).unwrap();
        }
        let f = RoleFlags {
            createrole: true,
            bypassrls: true,
            conn_limit: 3,
            valid_until: Some(i64::MAX),
            ..RoleFlags::NONE
        };
        s.set_flags("b", f);
        let bytes = serialize_users(&s);
        let back = deserialize_users(&bytes).unwrap();
        assert_eq!(back.get("a").unwrap().flags, RoleFlags::NONE);
        assert_eq!(back.get("b").unwrap().flags, f);
        // the layout before these: no block, so a non-superuser has none
        let mut old = bytes;
        old[0] = 0xfa;
        old.truncate(old.len() - 2 * 13 - 4);
        let back = deserialize_users(&old).unwrap();
        assert_eq!(back.get("b").unwrap().flags, RoleFlags::NONE);
    }
}
