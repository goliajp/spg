//! Which `pg_temp_N` each session's temporary objects go in. Every
//! connection's handle numbers from the one table in the shared state, so
//! two sessions never share a namespace (each handle numbered its sessions
//! from 1, and two clients' temporary tables of one name collided).

use crate::Engine;

impl Engine {
    /// The number of session `id`'s temporary namespace (0 for the engine's own), given out
    /// when first asked for.
    pub(crate) fn temp_number_of(&self, id: u32) -> usize {
        if id == 0 {
            return 0;
        }
        let mut numbers = self.shared.temp_numbers.lock();
        if let Some(&n) = numbers.get(&id) {
            return n;
        }
        let taken: alloc::collections::BTreeSet<usize> = numbers.values().copied().collect();
        // one of the first len + 1 is free
        let n = (1..=taken.len() + 1)
            .find(|n| !taken.contains(n))
            .unwrap_or(1);
        numbers.insert(id, n);
        n
    }

    pub(crate) fn temp_number(&self) -> usize {
        self.temp_number_of(crate::session_scope::current().id)
    }

    /// The session's `pg_temp_N`, once it has made one.
    pub(crate) fn made_temp_namespace(&self) -> Option<alloc::string::String> {
        let made = self.sess().temp_namespace_made;
        made.then(|| alloc::format!("pg_temp_{}", self.temp_number()))
    }
}
