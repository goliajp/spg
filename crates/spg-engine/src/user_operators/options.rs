//! The attributes `CREATE OPERATOR` and `ALTER OPERATOR … SET` give an
//! operator beyond its function and types: its selectivity estimators,
//! whether it hashes and merges, and its commutator and negator, checked
//! as PostgreSQL 18.6 checks them.

use alloc::string::String;

use spg_storage::{OperatorDef, OperatorKey};

use super::{operands, raised, symbol};
use crate::{Engine, EngineError};

/// What a statement asks of one estimator.
#[derive(Default)]
enum Estimator {
    #[default]
    Kept,
    Cleared,
    Named(String),
}

/// What a statement asks of the attributes; `None` leaves one as it is.
#[derive(Default)]
pub(super) struct Wanted {
    restrict: Estimator,
    join: Estimator,
    hashes: Option<bool>,
    merges: Option<bool>,
    pub(super) commutator: Option<String>,
    pub(super) negator: Option<String>,
}

impl Wanted {
    /// The attributes `opts` write, read as `ALTER` (`altering`) or
    /// `CREATE` reads them; the last of one written twice holds.
    pub(super) fn read(
        engine: &mut Engine,
        opts: &[(String, Option<String>)],
        altering: bool,
    ) -> Result<Self, EngineError> {
        let mut w = Self::default();
        for (option, value) in opts {
            match option.as_str() {
                "restrict" | "join" => {
                    let join = option == "join";
                    let found = match value.as_deref() {
                        Some(v) => Estimator::Named(estimator(v, join)?),
                        None => Estimator::Cleared,
                    };
                    *(if join { &mut w.join } else { &mut w.restrict }) = found;
                }
                "hashes" | "merges" => {
                    let on = match value.as_deref().map(str::to_ascii_lowercase).as_deref() {
                        None | Some("true" | "on" | "1") => true,
                        Some("false" | "off" | "0") => false,
                        Some(_) => {
                            return Err(raised(
                                "42601",
                                alloc::format!("{option} requires a Boolean value"),
                            ));
                        }
                    };
                    *(if option == "hashes" {
                        &mut w.hashes
                    } else {
                        &mut w.merges
                    }) = Some(on);
                }
                "commutator" | "negator" => {
                    let Some(v) = value.clone() else {
                        return Err(raised(
                            "42601",
                            alloc::format!("{option} requires a parameter"),
                        ));
                    };
                    *(if option == "commutator" {
                        &mut w.commutator
                    } else {
                        &mut w.negator
                    }) = Some(v);
                }
                "function" | "procedure" | "leftarg" | "rightarg" if altering => {
                    return Err(raised(
                        "42601",
                        alloc::format!("operator attribute \"{option}\" cannot be changed"),
                    ));
                }
                _ if altering => {
                    return Err(raised(
                        "42601",
                        alloc::format!("operator attribute \"{option}\" not recognized"),
                    ));
                }
                _ => engine.warning(alloc::format!(
                    "operator attribute \"{option}\" not recognized"
                )),
            }
        }
        Ok(w)
    }

    /// Refuse what `def` (its result boolean or not) cannot take: an
    /// estimator or a hash or merge for an operator not answering a
    /// boolean, and a hash or merge withdrawn once set.
    pub(super) fn check(&self, def: &OperatorDef, boolean: bool) -> Result<(), EngineError> {
        for (asked, what) in [(&self.restrict, "restriction"), (&self.join, "join")] {
            if matches!(asked, Estimator::Named(_)) && !boolean {
                return Err(raised(
                    "42P13",
                    alloc::format!("only boolean operators can have {what} selectivity"),
                ));
            }
        }
        let flags = [
            (self.merges, def.merges, "merges", "merge join"),
            (self.hashes, def.hashes, "hashes", "hash"),
        ];
        for (asked, set, option, verb) in flags {
            match asked {
                Some(false) if set => {
                    return Err(raised(
                        "42P13",
                        alloc::format!(
                            "operator attribute \"{option}\" cannot be changed if it has already been set"
                        ),
                    ));
                }
                Some(true) if !boolean => {
                    return Err(raised(
                        "42P13",
                        alloc::format!("only boolean operators can {verb}"),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn apply(&self, def: &mut OperatorDef) {
        for (asked, kept) in [
            (&self.restrict, &mut def.restrict),
            (&self.join, &mut def.join),
        ] {
            match asked {
                Estimator::Kept => {}
                Estimator::Cleared => *kept = None,
                Estimator::Named(n) => *kept = Some(n.clone()),
            }
        }
        def.hashes = self.hashes.unwrap_or(def.hashes);
        def.merges = self.merges.unwrap_or(def.merges);
    }
}

/// The built-in estimator `written` names, refused as PostgreSQL refuses
/// a function it cannot find with an estimator's arguments.
fn estimator(written: &str, join: bool) -> Result<String, EngineError> {
    let schema_ok = !spg_sql::namespace::is_qualified(written)
        || spg_sql::namespace::schema_of(written) == "pg_catalog";
    let bare = spg_sql::namespace::bare_of(written);
    match crate::system_catalog::selectivity_procs::estimator(bare, join) {
        Some((_, name)) if schema_ok => Ok(String::from(name)),
        _ => Err(raised(
            "42883",
            alloc::format!(
                "function {}({}) does not exist",
                spg_sql::namespace::display_key(written),
                if join {
                    "internal, oid, internal, smallint, internal"
                } else {
                    "internal, oid, internal, integer"
                }
            ),
        )),
    }
}

impl Engine {
    /// The operator `written` names as `key`'s commutator (its types
    /// swapped) or negator, as a key: refused when it is `key` named as its
    /// own negator, missing, only a shell, another than the one `key`
    /// already has, or another operator's already.
    pub(super) fn partner_operator(
        &self,
        written: &str,
        (key, def): (&OperatorKey, &OperatorDef),
        commutator: bool,
    ) -> Result<OperatorKey, EngineError> {
        let (option, name) = (
            if commutator { "commutator" } else { "negator" },
            self.object_create_key(written)?,
        );
        let target = if commutator {
            (name, key.2.clone(), key.1.clone())
        } else {
            (name, key.1.clone(), key.2.clone())
        };
        if !commutator && target == *key {
            return Err(raised(
                "42P13",
                String::from("operator cannot be its own negator"),
            ));
        }
        let cat = self.active_catalog();
        let partner = cat.user_operator(&target);
        if target != *key && partner.is_none_or(|p| p.function.is_empty()) {
            let left = Some(target.1.as_str()).filter(|l| !l.is_empty());
            let what = operands(cat, symbol(&target.0), left, &target.2);
            return Err(match partner {
                None => EngineError::Unsupported(alloc::format!("operator does not exist: {what}")),
                Some(_) => raised("42883", alloc::format!("operator is only a shell: {what}")),
            });
        }
        let current = if commutator {
            &def.commutator
        } else {
            &def.negator
        };
        if current.as_ref().is_some_and(|c| *c != target.0) {
            return Err(raised(
                "42P13",
                alloc::format!(
                    "operator attribute \"{option}\" cannot be changed if it has already been set"
                ),
            ));
        }
        let theirs = partner.and_then(|p| {
            if commutator {
                p.commutator.as_ref()
            } else {
                p.negator.as_ref()
            }
        });
        if let Some(other) = theirs.filter(|o| target != *key && **o != key.0) {
            return Err(raised(
                "42P13",
                alloc::format!(
                    "{option} operator {} is already the {option} of operator {}",
                    symbol(&target.0),
                    symbol(other)
                ),
            ));
        }
        Ok(target)
    }

    /// Point the operator `partner` back at `name` as its commutator or
    /// negator, when it names none.
    pub(super) fn link_back(&mut self, partner: &OperatorKey, name: &str, commutator: bool) {
        let Some(mut def) = self.active_catalog().user_operator(partner).cloned() else {
            return;
        };
        let field = if commutator {
            &mut def.commutator
        } else {
            &mut def.negator
        };
        if field.is_none() {
            *field = Some(String::from(name));
            self.active_catalog_mut()
                .set_user_operator(partner.clone(), def);
        }
    }

    /// Forget the operator `gone` wherever another names it as its
    /// commutator or negator.
    pub(super) fn unlink(&mut self, gone: &OperatorKey) {
        let (name, left, right) = gone;
        let named: alloc::vec::Vec<(OperatorKey, OperatorDef)> = self
            .active_catalog()
            .user_operators()
            .filter_map(|((n, l, r), d)| {
                let com = d.commutator.as_ref() == Some(name) && (r, l) == (left, right);
                let neg = d.negator.as_ref() == Some(name) && (l, r) == (left, right);
                let mut d = d.clone();
                if com {
                    d.commutator = None;
                }
                if neg {
                    d.negator = None;
                }
                (com || neg).then(|| ((n.clone(), l.clone(), r.clone()), d))
            })
            .collect();
        for (k, d) in named {
            self.active_catalog_mut().set_user_operator(k, d);
        }
    }
}
