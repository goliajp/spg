//! Operators made by `CREATE OPERATOR`: kept by their name and argument
//! types, listed in `pg_operator`, and called where an expression uses
//! them, as PostgreSQL 18.6 does.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CreateOperatorStatement, DropOperatorStatement};
use spg_storage::{OperatorDef, OperatorKey};

use crate::user_casts::{shown, type_key};
use crate::{Engine, EngineError, QueryResult};

mod call;
mod catalog;
pub(crate) use call::eval;
pub(crate) use catalog::{operator_name, pg_operator_rows, regoper_oid, regoperator_oid};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

/// The operator's symbol, without its schema.
fn symbol(name: &str) -> &str {
    spg_sql::namespace::bare_of(name)
}

/// `===(integer,integer)` / `~~~(NONE,integer)`, as `regoperator` and a
/// dependency message name an operator.
pub(crate) fn signature(cat: &spg_storage::Catalog, key: &OperatorKey) -> String {
    let (_, left, right) = key;
    let left = if left.is_empty() {
        String::from("NONE")
    } else {
        shown(cat, left)
    };
    alloc::format!("{}({left},{})", reached_name(cat, key), shown(cat, right))
}

/// The operator's symbol, with its schema when the search path reaches
/// another operator (or none) by the bare symbol over the same types.
pub(crate) fn reached_name(
    cat: &spg_storage::Catalog,
    (name, left, right): &OperatorKey,
) -> String {
    let reached = cat
        .operators_named(symbol(name))
        .into_iter()
        .find(|((_, l, r), _)| l == left && r == right)
        .is_some_and(|((k, ..), _)| k == name);
    if reached {
        String::from(symbol(name))
    } else {
        alloc::format!("{}.{}", spg_sql::namespace::schema_of(name), symbol(name))
    }
}

/// `integer === integer` / `=== integer`, as "operator does not exist"
/// names the operands.
fn operands(cat: &spg_storage::Catalog, op: &str, left: Option<&str>, right: &str) -> String {
    match left {
        Some(l) => alloc::format!("{} {op} {}", shown(cat, l), shown(cat, right)),
        None => alloc::format!("{op} {}", shown(cat, right)),
    }
}

impl Engine {
    pub(crate) fn exec_create_operator(
        &mut self,
        s: CreateOperatorStatement,
    ) -> Result<QueryResult, EngineError> {
        let name = self.object_create_key(&s.name)?;
        let Some(right) = s.right.as_deref() else {
            return Err(raised(
                "42P13",
                String::from(
                    "operator right argument type must be specified\nDETAIL:  Postfix operators are not supported.",
                ),
            ));
        };
        let Some(function) = s.function.as_deref() else {
            return Err(raised(
                "42P13",
                String::from("operator function must be specified"),
            ));
        };
        let cat = self.active_catalog();
        let ty = |w: &str| {
            type_key(cat, w).ok_or_else(|| {
                EngineError::Unsupported(alloc::format!("type \"{w}\" does not exist"))
            })
        };
        let left = s.left.as_deref().map(ty).transpose()?;
        let right_key = ty(right)?;
        let written: Vec<String> = s
            .left
            .iter()
            .cloned()
            .chain([String::from(right)])
            .collect();
        let fkey = match self.routine_key(function, Some(&written))? {
            Some(k) => k,
            None => {
                let shown_args: Vec<String> = left
                    .iter()
                    .chain([&right_key])
                    .map(|t| shown(cat, t))
                    .collect();
                return Err(EngineError::Unsupported(alloc::format!(
                    "function {}({}) does not exist",
                    spg_sql::namespace::display_key(function),
                    shown_args.join(", ")
                )));
            }
        };
        let key = (name, left.unwrap_or_default(), right_key);
        if cat.user_operator(&key).is_some() {
            return Err(raised(
                "42723",
                alloc::format!("operator {} already exists", symbol(&key.0)),
            ));
        }
        // a name written bare is in the schema a CREATE would make it in
        let commutator = s
            .commutator
            .map(|w| self.object_create_key(&w))
            .transpose()?;
        let negator = s.negator.map(|w| self.object_create_key(&w)).transpose()?;
        let def = OperatorDef {
            function: fkey,
            commutator,
            negator,
            owner: String::from(self.current_role()),
        };
        self.active_catalog_mut().add_user_operator(key, def);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    pub(crate) fn exec_drop_operator(
        &mut self,
        s: DropOperatorStatement,
    ) -> Result<QueryResult, EngineError> {
        // every operator is found before any is dropped
        let mut doomed = Vec::new();
        for (name, left, right) in &s.operators {
            let cat = self.active_catalog();
            let ty = |w: &str| {
                type_key(cat, w).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!("type \"{w}\" does not exist"))
                })
            };
            let left = left.as_deref().map(ty).transpose()?;
            let right = ty(right)?;
            // pg_catalog comes first on the path: a built-in one is required
            let oid = |k: &str| crate::conversions::regtype_name_to_oid(k);
            let (lo, ro) = (left.as_deref().map_or(Some(0), oid), oid(&right));
            let unqualified = !name.contains(spg_sql::namespace::SEP)
                || spg_sql::namespace::schema_of(name) == "pg_catalog";
            if unqualified
                && crate::system_catalog::builtin_operators()
                    .any(|(_, n, l, r)| n == symbol(name) && Some(l) == lo && Some(r) == ro)
            {
                let l = left
                    .as_deref()
                    .map_or_else(|| String::from("NONE"), |l| shown(cat, l));
                return Err(raised(
                    "2BP01",
                    alloc::format!(
                        "cannot drop operator {}({l},{}) because it is required by the database system",
                        symbol(name),
                        shown(cat, &right)
                    ),
                ));
            }
            let found = cat
                .operators_named(name)
                .into_iter()
                .find(|((_, l, r), _)| {
                    *r == right && Some(l.as_str()).filter(|l| !l.is_empty()) == left.as_deref()
                })
                .map(|(k, d)| (k.clone(), d.owner.clone()));
            match found {
                Some((key, owner)) => {
                    let sig = signature(cat, &key);
                    self.require_owner(Some(&owner), || alloc::format!("operator {sig}"))?;
                    doomed.push(key);
                }
                None if s.if_exists => self.notice(alloc::format!(
                    "operator {} does not exist, skipping",
                    symbol(name)
                )),
                None => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "operator does not exist: {}",
                        operands(cat, symbol(name), left.as_deref(), &right)
                    )));
                }
            }
        }
        let n = doomed.len();
        for key in &doomed {
            self.active_catalog_mut().drop_user_operator(key);
        }
        Ok(QueryResult::CommandOk {
            affected: n,
            modified_catalog: n > 0,
        })
    }

    /// The user operators that call the function `fkey`.
    pub(crate) fn operators_calling(&self, fkey: &str) -> Vec<OperatorKey> {
        self.operators_where(|_, d| d.function == fkey)
    }

    /// The user operators taking the type `key`.
    pub(crate) fn operators_on_type(&self, key: &str) -> Vec<OperatorKey> {
        self.operators_where(|(_, l, r), _| l == key || r == key)
    }

    fn operators_where(
        &self,
        keep: impl Fn(&OperatorKey, &OperatorDef) -> bool,
    ) -> Vec<OperatorKey> {
        let cat = self.active_catalog();
        let mut found: Vec<OperatorKey> = cat
            .user_operators()
            .filter(|(k, d)| keep(k, d))
            .map(|(k, _)| k.clone())
            .collect();
        // in the order they were made
        found.sort_by_key(|k| {
            cat.oid_of(
                spg_storage::OidClass::Operator,
                &spg_storage::operator_oid_key(k),
            )
        });
        found
    }
}
