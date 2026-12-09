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

    /// Whether session `id` owns temporary relations, which `end_session`
    /// drops from the committed database: ending it then writes there.
    #[must_use]
    pub fn session_owns_temp_relations(&self, id: u32) -> bool {
        let bag = if id == 0 {
            &self.session0
        } else {
            match self
                .session_slots
                .get(&id)
                .and_then(|&s| self.sessions.get(s))
            {
                Some(Some(e)) => &e.bag,
                _ => return false,
            }
        };
        !(bag.temp_tables.is_empty() && bag.temp_sequences.is_empty() && bag.temp_views.is_empty())
    }

    /// The session's `pg_temp_N`, once it has made one.
    pub(crate) fn made_temp_namespace(&self) -> Option<alloc::string::String> {
        let made = self.sess().temp_namespace_made;
        made.then(|| alloc::format!("pg_temp_{}", self.temp_number()))
    }
}

/// Refused, as `raised(sqlstate, message)` words it, when the body of
/// `def` may not run for the calling session, whose own temporary prefix
/// is `own`: one whose string escape decodes to NUL, and a SQL-standard
/// one bound to another session's temporary table, which PostgreSQL 18.6
/// lets no session read or write.
pub(crate) fn body_refused<E>(
    def: &spg_storage::FunctionDef,
    own: Option<&str>,
    raised: impl Fn(alloc::borrow::Cow<'static, str>, alloc::string::String) -> E,
) -> Result<(), E> {
    const MARKER: &str = "__spg_temp_";
    crate::fn_body::nul_refused(def, &raised)?;
    if !def
        .body_form
        .is_some_and(spg_sql::ast::BodyForm::is_standard)
    {
        return Ok(());
    }
    let mut rest = def.body.as_str();
    while let Some(at) = rest.find(MARKER) {
        let tail = &rest[at..];
        let Some(end) = tail[MARKER.len()..].find("__") else {
            break;
        };
        let prefix = &tail[..MARKER.len() + end + 2];
        if own != Some(prefix) {
            return Err(raised(
                alloc::borrow::Cow::Borrowed("0A000"),
                alloc::string::String::from("cannot access temporary tables of other sessions"),
            ));
        }
        rest = &tail[prefix.len()..];
    }
    Ok(())
}
