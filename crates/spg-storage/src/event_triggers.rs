//! The event triggers `CREATE EVENT TRIGGER` makes (`pg_event_trigger`),
//! by name (FILE_VERSION 122).

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// One event trigger: the event it fires on, the function it calls (its
/// storage key), `evtenabled` (`O`, `D`, `R`, `A`), the command tags it is
/// limited to (none for every tag), and its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventTriggerDef {
    pub event: String,
    pub function: String,
    pub enabled: u8,
    pub tags: Vec<String>,
    pub owner: String,
}

impl Catalog {
    /// The session database's event trigger `name`; each database has its own.
    #[must_use]
    pub fn event_trigger(&self, name: &str) -> Option<&EventTriggerDef> {
        self.event_triggers.get(self.db_local_key(name).as_ref())
    }

    /// The session database's event triggers, by name in name order.
    pub fn event_triggers(&self) -> impl Iterator<Item = (&str, &EventTriggerDef)> {
        (self.event_triggers.iter()).filter_map(|(k, def)| Some((self.local_name(k)?, def)))
    }

    /// Whether the session's database has an event trigger, asked before
    /// every statement.
    #[must_use]
    pub fn has_event_triggers(&self) -> bool {
        !self.event_triggers.is_empty() && self.event_triggers().next().is_some()
    }

    /// Make an event trigger and number it.
    pub fn add_event_trigger(&mut self, name: &str, def: EventTriggerDef) {
        let key = self.db_local_key(name).into_owned();
        self.assign_oid(OidClass::EventTrigger, &key);
        self.event_triggers.make_mut().insert(key, def);
    }

    /// Replace an event trigger's definition, keeping its number.
    pub fn set_event_trigger(&mut self, name: &str, def: EventTriggerDef) {
        let key = self.db_local_key(name).into_owned();
        self.event_triggers.make_mut().insert(key, def);
    }

    /// Rename an event trigger, keeping its number.
    pub fn rename_event_trigger(&mut self, from: &str, to: &str) {
        let (from, to) = (
            self.db_local_key(from).into_owned(),
            self.db_local_key(to).into_owned(),
        );
        if let Some(def) = self.event_triggers.make_mut().remove(&from) {
            self.event_triggers.make_mut().insert(to.clone(), def);
            self.move_oid(OidClass::EventTrigger, &from, &to);
        }
    }

    /// The function keyed `old` has the key `new` now: every event trigger
    /// that calls it follows.
    pub(crate) fn retarget_event_triggers(&mut self, old: &str, new: &str) {
        if self.event_triggers.values().any(|d| d.function == old) {
            let defs = self.event_triggers.make_mut().values_mut();
            defs.filter(|d| d.function == old)
                .for_each(|d| d.function = String::from(new));
        }
    }

    /// Drop an event trigger; `true` when there was one.
    pub fn drop_event_trigger(&mut self, name: &str) -> bool {
        let key = self.db_local_key(name).into_owned();
        let gone = self.event_triggers.make_mut().remove(&key).is_some();
        if gone {
            self.forget_oid(OidClass::EventTrigger, &key);
        }
        gone
    }

    /// A dropped database's event triggers (keys starting `prefix`).
    pub(crate) fn forget_database_event_triggers(&mut self, prefix: &str) {
        let keys: Vec<String> = (self.event_triggers.keys())
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        for key in keys {
            self.event_triggers.make_mut().remove(&key);
            self.forget_oid(OidClass::EventTrigger, &key);
        }
    }

    /// A renamed database's event triggers, from keys starting `old` to `new`.
    pub(crate) fn move_database_event_triggers(&mut self, old: &str, new: &str) {
        let keys: Vec<String> = (self.event_triggers.keys())
            .filter(|k| k.starts_with(old))
            .cloned()
            .collect();
        for from in keys {
            let to = alloc::format!("{new}{}", &from[old.len()..]);
            let def = self
                .event_triggers
                .make_mut()
                .remove(&from)
                .expect("listed");
            self.event_triggers.make_mut().insert(to.clone(), def);
            self.move_oid(OidClass::EventTrigger, &from, &to);
        }
    }

    pub(crate) fn write_event_triggers(&self, out: &mut Vec<u8>) {
        let count = |n: usize| u32::try_from(n).expect("≤ 4G entries");
        write_u32(out, count(self.event_triggers.len()));
        for (name, def) in self.event_triggers.iter() {
            write_str(out, name);
            write_str(out, &def.event);
            write_str(out, &def.function);
            out.push(def.enabled);
            write_u32(out, count(def.tags.len()));
            for t in &def.tags {
                write_str(out, t);
            }
            write_str(out, &def.owner);
        }
    }

    pub(crate) fn read_event_triggers(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let event = cur.read_str()?;
            let function = cur.read_str()?;
            let enabled = cur.read_u8()?;
            let tags = (0..cur.read_u32()?)
                .map(|_| cur.read_str())
                .collect::<Result<Vec<_>, _>>()?;
            let def = EventTriggerDef {
                event,
                function,
                enabled,
                tags,
                owner: cur.read_str()?,
            };
            self.event_triggers.make_mut().insert(name, def);
        }
        Ok(())
    }
}
