//! `ALTER SUBSCRIPTION`'s forms but OWNER TO, as PostgreSQL 18.6 takes them.
//! A subscription follows its publications whole, so a refresh has nothing
//! to fetch but the rows a newly published table already has, which SPG
//! does not copy: a refresh is refused unless `copy_data = false`. An
//! option SPG does not implement is refused at any value but its default,
//! as CREATE SUBSCRIPTION refuses it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    AlterSubscriptionAction as A, AlterSubscriptionStatement, PublicationOption, PublicationVerb,
};

use super::options::{Options, boolean, copy_refused, hinted, raised, slot_name};
use super::{Subscription, Subscriptions};
use crate::{Engine, EngineError, QueryResult};

impl Subscriptions {
    fn replace(&mut self, name: &str, sub: Subscription) {
        if let Some(s) = self.inner.get_mut(name) {
            *s = sub;
        }
    }

    fn rename(&mut self, from: &str, to: String) {
        if let Some(sub) = self.inner.remove(from) {
            self.inner.insert(to, sub);
        }
    }
}

/// PostgreSQL's check of a connection string's form: every word is `key=value`.
pub(super) fn check_conninfo(conn: &str) -> Result<(), EngineError> {
    match conn.split_whitespace().find(|w| !w.contains('=')) {
        Some(word) => Err(raised(
            "42601",
            alloc::format!(
                "invalid connection string syntax: missing \"=\" after \"{word}\" in connection info string\n"
            ),
        )),
        None => Ok(()),
    }
}

/// The options a refresh takes, `copy_data` and (but for REFRESH) `refresh`;
/// whether it refreshes, and whether that refresh would copy rows.
fn refresh_options(
    written: &[PublicationOption],
    takes_refresh: bool,
) -> Result<(bool, bool), EngineError> {
    let mut refresh = true;
    let mut copy = true;
    let mut seen: Vec<&str> = Vec::new();
    for o in written {
        if seen.contains(&o.name.as_str()) {
            return Err(raised("42601", "conflicting or redundant options".into()));
        }
        seen.push(&o.name);
        match o.name.as_str() {
            "refresh" if takes_refresh => refresh = boolean(o)?,
            "copy_data" => copy = boolean(o)?,
            other => {
                return Err(raised(
                    "42601",
                    alloc::format!("unrecognized subscription parameter: \"{other}\""),
                ));
            }
        }
    }
    Ok((refresh, copy))
}

/// What `SET (…)` does to the slot name.
enum Slot {
    Kept,
    /// `None` for `slot_name = NONE`.
    Set(Option<String>),
}

/// `SET (…)`: its options checked as CREATE checks them, those only CREATE
/// takes refused.
fn set_options(written: &[PublicationOption]) -> Result<Slot, EngineError> {
    let mut slot = Slot::Kept;
    let mut seen: Vec<&str> = Vec::new();
    for o in written {
        if seen.contains(&o.name.as_str()) {
            return Err(raised("42601", "conflicting or redundant options".into()));
        }
        seen.push(&o.name);
        match o.name.as_str() {
            "connect" | "enabled" | "create_slot" | "copy_data" => {
                return Err(raised(
                    "42601",
                    alloc::format!("unrecognized subscription parameter: \"{}\"", o.name),
                ));
            }
            "slot_name" => slot = Slot::Set(slot_name(o.value.as_deref().unwrap_or_default())?),
            _ => {
                Options::read("", core::slice::from_ref(o))?;
            }
        }
    }
    Ok(slot)
}

/// `SKIP (lsn = …)`: NONE clears a skip there is none of; a position is
/// refused, SPG's being no PostgreSQL LSN.
fn skip(written: &[PublicationOption]) -> Result<(), EngineError> {
    let [o] = written else {
        return Err(raised("42601", "syntax error in SKIP options".into()));
    };
    if o.name != "lsn" {
        return Err(raised(
            "42601",
            alloc::format!("unrecognized subscription parameter: \"{}\"", o.name),
        ));
    }
    let v = o.value.as_deref().unwrap_or_default();
    if v.eq_ignore_ascii_case("none") {
        return Ok(());
    }
    let lsn = v.split_once('/').is_some_and(|(hi, lo)| {
        let hex =
            |s: &str| !s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
        hex(hi) && hex(lo)
    });
    if !lsn {
        return Err(raised(
            "22P02",
            alloc::format!("invalid input syntax for type pg_lsn: \"{v}\""),
        ));
    }
    Err(raised(
        "0A000",
        alloc::format!("subscription parameter \"lsn\" = {v} is not supported"),
    ))
}

impl Engine {
    pub(crate) fn exec_alter_subscription(
        &mut self,
        s: AlterSubscriptionStatement,
    ) -> Result<QueryResult, EngineError> {
        let name = s.name;
        let Some(mut sub) = self.world.subscriptions.get(&name).cloned() else {
            return Err(raised(
                "42704",
                alloc::format!("subscription \"{name}\" does not exist"),
            ));
        };
        let kind = spg_storage::NonTableKind::Subscription;
        let owner = self
            .active_catalog()
            .object_owner(kind, &name)
            .map(String::from);
        self.require_owner(owner.as_deref(), || alloc::format!("subscription {name}"))?;
        // the subscriptions are not undone with a transaction: refused in one
        if self.sess().routine_depth > 0 || self.current_tx.is_some_and(|tx| self.is_tx_open(tx)) {
            return Err(raised(
                "25001",
                "ALTER SUBSCRIPTION cannot run inside a transaction block".into(),
            ));
        }
        let disabled = |what: &str, hint: Option<String>| {
            let e = raised(
                "55000",
                alloc::format!("{what} is not allowed for disabled subscriptions"),
            );
            match hint {
                Some(h) => hinted(e, &h),
                None => e,
            }
        };
        match s.action {
            A::Enable if sub.slot_name.is_none() => {
                return Err(raised(
                    "55000",
                    "cannot enable subscription that does not have a slot name".into(),
                ));
            }
            A::Enable => sub.enabled = true,
            A::Disable => sub.enabled = false,
            A::Connection(c) => {
                check_conninfo(&c)?;
                sub.conn_str = c;
            }
            A::Publication {
                verb,
                names,
                options,
            } => {
                if let Some(n) = names
                    .iter()
                    .enumerate()
                    .find_map(|(i, n)| names[..i].contains(n).then_some(n))
                {
                    return Err(raised(
                        "42710",
                        alloc::format!("publication name \"{n}\" used more than once"),
                    ));
                }
                let (refresh, copy) = refresh_options(&options, true)?;
                let word = match verb {
                    PublicationVerb::Set => "SET",
                    PublicationVerb::Add => "ADD",
                    PublicationVerb::Drop => "DROP",
                };
                match verb {
                    PublicationVerb::Set => sub.publications = names,
                    PublicationVerb::Add => {
                        if let Some(n) = names.iter().find(|n| sub.publications.contains(n)) {
                            return Err(raised(
                                "42710",
                                alloc::format!(
                                    "publication \"{n}\" is already in subscription \"{name}\""
                                ),
                            ));
                        }
                        sub.publications.extend(names);
                    }
                    PublicationVerb::Drop => {
                        if let Some(n) = names.iter().find(|n| !sub.publications.contains(n)) {
                            return Err(raised(
                                "42P17",
                                alloc::format!(
                                    "publication \"{n}\" is not in subscription \"{name}\""
                                ),
                            ));
                        }
                        sub.publications.retain(|p| !names.contains(p));
                        if sub.publications.is_empty() {
                            return Err(raised(
                                "42P17",
                                "cannot drop all the publications from a subscription".into(),
                            ));
                        }
                    }
                }
                if refresh && !sub.enabled {
                    let hint = alloc::format!(
                        "Use ALTER SUBSCRIPTION ... {word} PUBLICATION ... WITH (refresh = false)."
                    );
                    return Err(disabled("ALTER SUBSCRIPTION with refresh", Some(hint)));
                }
                if refresh && copy {
                    return Err(copy_refused(
                        "Pass copy_data = false, or refresh = false; rows the newly published \
                         tables already have are not copied.",
                    ));
                }
            }
            A::Refresh(options) => {
                let (_, copy) = refresh_options(&options, false)?;
                if !sub.enabled {
                    return Err(disabled("ALTER SUBSCRIPTION ... REFRESH", None));
                }
                if copy {
                    return Err(copy_refused(
                        "Pass copy_data = false; rows the newly published tables already have \
                         are not copied.",
                    ));
                }
            }
            A::Options(options) => {
                if let Slot::Set(slot) = set_options(&options)? {
                    if slot.is_none() && sub.enabled {
                        return Err(raised(
                            "55000",
                            "cannot set slot_name = NONE for enabled subscription".into(),
                        ));
                    }
                    sub.slot_name = slot;
                }
            }
            A::Skip(options) => skip(&options)?,
            A::Rename(to) => {
                if self.world.subscriptions.contains(&to) {
                    return Err(raised(
                        "42710",
                        alloc::format!("subscription \"{to}\" already exists"),
                    ));
                }
                self.world.subscriptions.rename(&name, to.clone());
                let cat = self.active_catalog_mut();
                cat.clear_object_owner(kind, &name);
                if let Some(o) = owner {
                    cat.set_object_owner(kind, &to, &o);
                }
                return Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: true,
                });
            }
        }
        self.world.subscriptions.replace(&name, sub);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }
}
