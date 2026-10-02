//! Role membership, as `pg_auth_members` holds it: one row per member,
//! role and grantor, each with its ADMIN, INHERIT and SET options. A role
//! has another's privileges through any row that INHERITs, may `SET ROLE`
//! to it through any row with SET, and may grant it through ADMIN.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use super::{UserDeserializeError, UserStore, take};

/// v9: v8 followed by every membership row with its grantor and options.
pub(super) const ROLE_GRANTS_FORMAT_MARKER: u8 = 0xf8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemberOpts {
    pub admin: bool,
    pub inherit: bool,
    pub set: bool,
}

/// (member, role, grantor); an empty grantor is the bootstrap superuser.
pub(crate) type MemberKey = (String, String, String);

impl UserStore {
    /// `GRANT role TO member` as a superuser grants it with no options:
    /// INHERIT follows the member's attribute.
    pub fn add_member(&mut self, role: &str, member: &str) {
        let inherit = self.users.get(member).is_none_or(|r| r.inherit);
        let key = (String::from(member), String::from(role), String::new());
        self.memberships.entry(key).or_insert(MemberOpts {
            admin: false,
            inherit,
            set: true,
        });
    }

    /// The row `grantor` granted, if there is one.
    #[must_use]
    pub fn member_grant(&self, role: &str, member: &str, grantor: &str) -> Option<MemberOpts> {
        self.memberships
            .get(&(member.into(), role.into(), grantor.into()))
            .copied()
    }

    pub fn set_member_grant(&mut self, role: &str, member: &str, grantor: &str, o: MemberOpts) {
        self.memberships
            .insert((member.into(), role.into(), grantor.into()), o);
    }

    pub fn drop_member_grant(&mut self, role: &str, member: &str, grantor: &str) -> bool {
        self.memberships
            .remove(&(member.into(), role.into(), grantor.into()))
            .is_some()
    }

    /// Every row: member, role, grantor, options.
    pub fn grants(&self) -> impl Iterator<Item = (&str, &str, &str, MemberOpts)> {
        self.memberships
            .iter()
            .map(|((m, r, g), o)| (m.as_str(), r.as_str(), g.as_str(), *o))
    }

    /// Every (member, role) pair, whoever granted it.
    pub fn all_memberships(&self) -> impl Iterator<Item = (&str, &str)> {
        let mut seen = BTreeSet::new();
        self.memberships
            .keys()
            .map(|(m, r, _)| (m.as_str(), r.as_str()))
            .filter(move |p| seen.insert(*p))
    }

    /// The roles `member` reaches by one row that `keep` accepts.
    fn reached(&self, member: &str, keep: impl Fn(&MemberOpts) -> bool) -> Vec<String> {
        self.memberships
            .iter()
            .filter(|((m, _, _), o)| m.eq_ignore_ascii_case(member) && keep(o))
            .map(|((_, r, _), _)| r.clone())
            .collect()
    }

    /// Every role `member` reaches through rows `keep` accepts, lowercased.
    fn closure(&self, member: &str, keep: impl Fn(&MemberOpts) -> bool) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue = alloc::vec![String::from(member)];
        while let Some(cur) = queue.pop() {
            for r in self.reached(&cur, &keep) {
                if seen.insert(r.to_ascii_lowercase()) {
                    queue.push(r);
                }
            }
        }
        seen
    }

    /// Every role `member` belongs to, directly or not, by any row.
    #[must_use]
    pub fn memberships_of_transitive(&self, member: &str) -> BTreeSet<String> {
        self.closure(member, |_| true)
    }

    /// The roles `member` may `SET ROLE` to (not itself).
    #[must_use]
    pub fn settable_roles(&self, member: &str) -> BTreeSet<String> {
        self.closure(member, |o| o.set)
    }

    /// Every role whose privileges `role` holds: itself, and every role it
    /// reaches through rows that INHERIT.
    #[must_use]
    pub fn effective_roles(&self, role: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        out.insert(String::from(role));
        let mut queue = alloc::vec![String::from(role)];
        while let Some(cur) = queue.pop() {
            for r in self.reached(&cur, |o| o.inherit) {
                if out.insert(r.clone()) {
                    queue.push(r);
                }
            }
        }
        out
    }

    /// Does a row of its own give `member` ADMIN on `role`?
    #[must_use]
    pub fn member_grant_admin_by(&self, member: &str, role: &str) -> bool {
        self.memberships
            .iter()
            .any(|((m, r, _), o)| o.admin && r == role && m.eq_ignore_ascii_case(member))
    }

    /// Does `member`, or a role it belongs to, hold ADMIN on `role`?
    #[must_use]
    pub fn has_admin(&self, member: &str, role: &str) -> bool {
        let mut who = self.memberships_of_transitive(member);
        who.insert(member.to_ascii_lowercase());
        self.memberships
            .iter()
            .any(|((m, r, _), o)| o.admin && r == role && who.contains(&m.to_ascii_lowercase()))
    }

    /// A dropped role's rows, as member or as the role granted.
    pub(super) fn forget_memberships(&mut self, name: &str) {
        self.memberships
            .retain(|(m, r, _), _| m != name && r != name);
    }

    pub(super) fn rename_in_memberships(&mut self, old: &str, new: &str) {
        let rename = |s: &String| {
            if s == old {
                String::from(new)
            } else {
                s.clone()
            }
        };
        self.memberships = core::mem::take(&mut self.memberships)
            .into_iter()
            .map(|((m, r, g), o)| ((rename(&m), rename(&r), rename(&g)), o))
            .collect();
    }

    pub(super) fn write_grants(&self, out: &mut Vec<u8>) {
        let n = u32::try_from(self.memberships.len()).expect("≤ 4G memberships");
        out.extend_from_slice(&n.to_le_bytes());
        for ((m, r, g), o) in &self.memberships {
            for s in [m, r, g] {
                let l = u16::try_from(s.len()).expect("≤ 65k name");
                out.extend_from_slice(&l.to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            out.push(u8::from(o.admin) | u8::from(o.inherit) << 1 | u8::from(o.set) << 2);
        }
    }

    /// Replaces the rows the older pair block was read into.
    pub(super) fn read_grants(
        &mut self,
        buf: &[u8],
        p: &mut usize,
    ) -> Result<(), UserDeserializeError> {
        self.memberships.clear();
        let n = u32::from_le_bytes(take(p, 4, buf)?.try_into().unwrap());
        for _ in 0..n {
            let mut name = || -> Result<String, UserDeserializeError> {
                let l = u16::from_le_bytes(take(p, 2, buf)?.try_into().unwrap()) as usize;
                core::str::from_utf8(take(p, l, buf)?)
                    .map(String::from)
                    .map_err(|_| UserDeserializeError::InvalidUtf8)
            };
            let key = (name()?, name()?, name()?);
            let b = take(p, 1, buf)?[0];
            let o = MemberOpts {
                admin: b & 1 != 0,
                inherit: b & 2 != 0,
                set: b & 4 != 0,
            };
            self.memberships.insert(key, o);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Role, SALT_LEN, UserStore, deserialize_users, serialize_users};
    use super::MemberOpts;

    #[test]
    fn rows_keep_their_grantor_and_options_through_a_snapshot() {
        let mut s = UserStore::new();
        for n in ["g", "a", "m"] {
            s.create(n, "pw", Role::None, [7; SALT_LEN]).unwrap();
        }
        let o = MemberOpts {
            admin: true,
            inherit: false,
            set: false,
        };
        s.set_member_grant("g", "a", "", o);
        s.add_member("g", "m");
        s.set_member_grant("g", "m", "a", MemberOpts { admin: false, ..o });
        let back = deserialize_users(&serialize_users(&s)).unwrap();
        assert_eq!(back.member_grant("g", "a", ""), Some(o));
        assert_eq!(back.grants().count(), 3);
        assert!(back.has_admin("a", "g") && !back.has_admin("m", "g"));
        // the layout before rows: one pair each, granted by the bootstrap role
        let mut old = serialize_users(&s);
        old[0] = 0xf9;
        let tail = 4 + [("a", "g", ""), ("m", "g", ""), ("m", "g", "a")]
            .iter()
            .map(|(m, r, g)| 6 + m.len() + r.len() + g.len() + 1)
            .sum::<usize>();
        old.truncate(old.len() - tail);
        let back = deserialize_users(&old).unwrap();
        assert_eq!(back.grants().count(), 2);
        assert!(!back.has_admin("a", "g"));
    }
}
