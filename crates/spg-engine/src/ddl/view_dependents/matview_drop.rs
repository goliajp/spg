//! `DROP MATERIALIZED VIEW`, walking what depends on each view as
//! `DROP VIEW` does: the views and materialized views over it, the
//! routines whose bodies read it, and the uses of its row type.

use alloc::string::String;
use alloc::vec::Vec;

use super::ViewDrop;
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// `DROP MATERIALIZED VIEW [IF EXISTS] name [, name…] [CASCADE]`.
    /// A statement a release before this one logged took the views alone,
    /// and replays so.
    pub(crate) fn drop_materialized_views(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        if crate::replay_mode::older_release() {
            return self.exec_drop_materialized_view(names, if_exists);
        }
        let mut keys: Vec<String> = Vec::new();
        for written in names {
            let key = self.relation_key(written);
            if !self
                .active_catalog()
                .materialized_views()
                .contains_key(&key)
            {
                self.drop_target_missing("materialized view", written, if_exists)?;
                continue;
            }
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        if !keys.is_empty() {
            let found = self.view_drop_walk(&keys, &mut None);
            self.settle_view_drop(&keys, found, cascade)?;
        }
        self.exec_drop_materialized_view(&keys, true)
    }

    /// Forget the delta-maintenance state kept for the materialized view
    /// `key`, so a relation later created under the name starts with none.
    pub(crate) fn retire_matview_maintenance(&mut self, key: &str) {
        self.world.matview_maintainable.remove(key);
        self.world.matview_delta_buf.remove(key);
        self.world.matview_delta_overflow.remove(key);
        self.world.matview_refresh_watermark.remove(key);
        self.world.matview_row_map.remove(key);
    }

    /// Refuse the drop of `keys` while `found` holds anything, unless
    /// CASCADE; else tell what goes and take it.
    pub(super) fn settle_view_drop(
        &mut self,
        keys: &[String],
        found: ViewDrop,
        cascade: bool,
    ) -> Result<(), EngineError> {
        if !found.lines.is_empty() && !cascade {
            let what = match keys {
                [one] => alloc::format!(
                    "{} {}",
                    self.relation_kind(one),
                    super::super::sequence_drop::shown_relation(self.active_catalog(), one)
                ),
                _ => String::from("desired object(s)"),
            };
            let them = if keys.len() == 1 { "it" } else { "them" };
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {what} because other objects depend on {them}\nDETAIL:  {}\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                found.lines.join("\n")
            )));
        }
        self.notice_dropped(&found.told);
        // what depends through routines first, then the uses themselves
        let index = alloc::rc::Rc::clone(found.walk.bodies());
        self.take_dependents(found.walk.into_deps())?;
        for plan in found.type_uses {
            self.drop_type_uses(plan, &index)?;
        }
        Ok(())
    }
}
