//! A transaction's copy of the role store, merged at COMMIT.

use alloc::collections::BTreeSet;
use alloc::string::String;

use super::UserStore;

impl UserStore {
    /// A transaction's copy merged with `theirs`, the committed store now,
    /// against `start`, the committed store it was copied from: a role or
    /// a membership the transaction left as it found it is theirs.
    #[must_use]
    pub(crate) fn merged_with(mut self, start: &UserStore, theirs: &UserStore) -> UserStore {
        let names: BTreeSet<String> = self
            .users
            .keys()
            .chain(theirs.users.keys())
            .chain(start.users.keys())
            .cloned()
            .collect();
        for n in names {
            if self.users.get(&n) == start.users.get(&n) {
                match theirs.users.get(&n) {
                    Some(r) => {
                        self.users.insert(n, r.clone());
                    }
                    None => {
                        self.users.remove(&n);
                    }
                }
            }
        }
        let rows: BTreeSet<_> = self
            .memberships
            .keys()
            .chain(theirs.memberships.keys())
            .chain(start.memberships.keys())
            .cloned()
            .collect();
        for k in rows {
            if self.memberships.get(&k) == start.memberships.get(&k) {
                match theirs.memberships.get(&k) {
                    Some(o) => {
                        self.memberships.insert(k, *o);
                    }
                    None => {
                        self.memberships.remove(&k);
                    }
                }
            }
        }
        self.renumber_clashes(start, theirs);
        self
    }
}
