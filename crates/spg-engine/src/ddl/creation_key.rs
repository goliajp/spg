//! The key a relation a statement creates is stored under.

use alloc::string::String;

use crate::{Engine, EngineError};

impl Engine {
    /// 9.0.0 (C9) — the key an unqualified CREATE puts the relation under:
    /// the first existing schema on the path. Written and temporary schemas
    /// are already resolved.
    pub(crate) fn creation_key(
        &self,
        name: &str,
        written_qualified: bool,
    ) -> Result<String, EngineError> {
        // A temporary relation has a namespace of its own, and an
        // internally synthesised one belongs to no database.
        if name.starts_with(spg_storage::Catalog::TEMP_NAME_MARKER)
            || name.starts_with(spg_storage::Catalog::INTERNAL_NAME_MARKER)
        {
            return Ok(String::from(name));
        }
        let cat = self.active_catalog();
        // 9.0.2 (C9) — a schema the client WROTE is final: `public.t2`
        // arrives looking like `t2` (sentori: 9.0.1 put it in `sa`).
        let key = if written_qualified || spg_sql::namespace::is_qualified(name) {
            String::from(name)
        } else {
            match cat
                .effective_search_path()
                .iter()
                .find(|s| cat.schema_exists(s))
                .cloned()
            {
                Some(schema) => spg_sql::namespace::qualified_key(&schema, name),
                None if crate::replay_mode::active() && crate::replay_mode::older_release() => {
                    // before 9.2, a committed CREATE with no schema on the path used public
                    String::from(name)
                }
                None => {
                    return Err(EngineError::Unsupported(String::from(
                        "no schema has been selected to create in",
                    )));
                }
            }
        };
        Ok(self.qualified_creation_key(&key))
    }

    /// 9.0.0 (C8) — a key that names its schema, inside the database this session is on.
    pub(crate) fn qualified_creation_key(&self, key: &str) -> String {
        // a MySQL `db.t` names its database
        if spg_sql::namespace::database_of(key).is_some_and(|d| !d.is_empty()) {
            return self.active_catalog().in_this_database(key).into_owned();
        }
        match self.active_catalog().effective_database() {
            None => String::from(key),
            Some(db) => {
                let (schema, name) = spg_sql::namespace::split_key(key);
                spg_sql::namespace::database_key(&db, schema, name)
            }
        }
    }
}
