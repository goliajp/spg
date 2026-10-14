//! What depends on a dictionary: the configurations that map to it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::raised;
use crate::{Engine, EngineError};

impl Engine {
    /// Refuse to drop a dictionary a configuration maps to, or with
    /// CASCADE drop those configurations.
    pub(super) fn drop_ts_dict_dependents(
        &mut self,
        key: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let users: Vec<String> = self
            .active_catalog()
            .ts_configs()
            .filter(|c| c.map.iter().any(|(_, ds)| ds.iter().any(|d| d == key)))
            .map(|c| c.key.clone())
            .collect();
        if users.is_empty() {
            return Ok(());
        }
        let shown_dict = self.ts_dict_shown(key);
        let listed: Vec<(&'static str, String)> = users
            .iter()
            .map(|c| ("text search configuration", self.ts_config_shown(c)))
            .collect();
        if !cascade {
            let detail: Vec<String> = listed
                .iter()
                .map(|(kind, n)| {
                    format!("{kind} {n} depends on text search dictionary {shown_dict}")
                })
                .collect();
            return Err(raised(
                "2BP01",
                format!(
                    "cannot drop text search dictionary {shown_dict} because other objects \
                     depend on it\nDETAIL:  {}\nHINT:  Use DROP ... CASCADE to drop the \
                     dependent objects too.",
                    detail.join("\n")
                ),
            ));
        }
        self.notice_cascade(&listed);
        for c in users {
            self.drop_ts_config_dependents(&c, true)?;
            self.active_catalog_mut().drop_ts_config(&c);
        }
        Ok(())
    }

    /// Rekey a dictionary; the configurations that map to it follow it.
    pub(super) fn move_ts_dict(
        &mut self,
        key: &str,
        new_key: &str,
        bare: &str,
        schema: &str,
    ) -> Result<(), EngineError> {
        if !self.active_catalog_mut().rekey_ts_dict(key, new_key) {
            return Err(raised(
                "42710",
                format!("text search dictionary \"{bare}\" already exists in schema \"{schema}\""),
            ));
        }
        // the configurations that map to it follow it
        let configs: Vec<_> = self.active_catalog().ts_configs().cloned().collect();
        for c in configs {
            let map: Vec<(i32, Vec<String>)> = c
                .map
                .iter()
                .map(|(t, ds)| {
                    let ds = ds
                        .iter()
                        .map(|d| {
                            if d == key {
                                String::from(new_key)
                            } else {
                                d.clone()
                            }
                        })
                        .collect();
                    (*t, ds)
                })
                .collect();
            if map != c.map {
                self.active_catalog_mut().set_ts_config_map(&c.key, map);
            }
        }
        Ok(())
    }
}
