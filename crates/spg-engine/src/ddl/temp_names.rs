//! The name a temporary relation is known by in its session.

use alloc::string::String;

use crate::{Engine, EngineError};

impl Engine {
    /// The bare name a temporary relation takes, from the key `CREATE`
    /// placed it at: a written schema is refused as on PostgreSQL 18.6, and
    /// the search path plays no part, the temporary namespace coming first
    /// on it.
    pub(super) fn temp_logical(
        &self,
        key: &str,
        written_qualified: bool,
    ) -> Result<String, EngineError> {
        if written_qualified {
            return Err(EngineError::Unsupported(String::from(
                "cannot create temporary relation in non-temporary schema",
            )));
        }
        Ok(String::from(spg_sql::namespace::bare_of(key)))
    }

    /// The key the relation stored at `old` takes renamed to `new`: in its
    /// schema, and a temporary one in the session's temporary namespace (it
    /// left it for `public`, made permanent).
    pub(crate) fn renamed_relation_key(old: &str, new: &str) -> String {
        let bare = spg_sql::namespace::bare_of(old);
        let prefix = bare
            .strip_prefix(spg_storage::Catalog::TEMP_NAME_MARKER)
            .and_then(|rest| rest.split_once("__"))
            .map_or(0, |(id, _)| {
                spg_storage::Catalog::TEMP_NAME_MARKER.len() + id.len() + 2
            });
        let at = old.len() - bare.len();
        alloc::format!("{}{}{new}", &old[..at], &bare[..prefix])
    }

    /// After a rename from `old` to `new`, the session's list of its temporary relations follows.
    pub(crate) fn follow_temp_rename(&mut self, old: &str, new: &str) {
        let (from, to) = (
            spg_storage::shown_relname(old),
            spg_storage::shown_relname(new),
        );
        if from == spg_sql::namespace::relname(old) {
            return;
        }
        let (from, to) = (String::from(from), String::from(to));
        let bag = self.sess_mut();
        for set in [
            &mut bag.temp_tables,
            &mut bag.temp_sequences,
            &mut bag.temp_views,
        ] {
            if set.remove(&from) {
                set.insert(to.clone());
            }
        }
    }
}
