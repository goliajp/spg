//! The stored query a materialized view is refreshed from.

use alloc::string::String;

use crate::{Engine, EngineError};

impl Engine {
    /// The body of the materialized view `name` (a key). A missing name and
    /// one of another kind fail differently, as in PG.
    pub(super) fn matview_source(&self, name: &str) -> Result<String, EngineError> {
        let cat = self.active_catalog();
        let Some(source) = cat.materialized_views().get(name) else {
            return Err(EngineError::Unsupported(if cat.get(name).is_some() {
                alloc::format!("\"{name}\" is not a materialized view")
            } else {
                alloc::format!("relation \"{name}\" does not exist")
            }));
        };
        Ok(source.clone())
    }
}
