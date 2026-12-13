//! Operators made by `CREATE OPERATOR`: kept by their name and argument
//! types, listed in `pg_operator`, and called where an expression uses
//! them, as PostgreSQL 18.6 does.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CreateOperatorStatement, Expr};
use spg_storage::{OperatorDef, OperatorKey};

use crate::user_casts::{shown, type_key};
use crate::{Engine, EngineError, QueryResult};

mod alter;
mod builtin;
pub(crate) mod builtin_named;
mod call;
mod catalog;
mod drop;
pub(crate) mod extension_spelling;
mod options;
pub(crate) use call::{binary_builtin_type, eval, prefix_function};
pub(crate) use catalog::{operator_name, pg_operator_rows, regoper_oid, regoperator_oid};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

/// The user type (enum or domain) an operand is declared as: a column's,
/// found by its qualified name as a joined row names it, or a cast's.
pub(crate) fn declared_user_type<'e>(
    e: &'e Expr,
    ctx: &'e crate::eval::EvalContext<'_>,
) -> Option<&'e str> {
    if let Expr::Column(c) = e {
        let col = ctx
            .columns
            .get(crate::eval::compiled::compile_column_pos(c, ctx)?)?;
        return col
            .user_enum_type
            .as_deref()
            .or(col.user_domain_type.as_deref());
    }
    crate::eval::expr_enum_type_name_pub(e, ctx.columns)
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
        // an extension's type as its schema names it is the built-in one the function takes
        let as_written =
            |w: &String, key: &String| match crate::system_catalog::extension_types::extension_of(
                key,
            ) {
                Some(_) => key.clone(),
                None => w.clone(),
            };
        let written: Vec<String> = (s.left.iter().zip(&left))
            .map(|(w, k)| as_written(w, k))
            .chain([as_written(&String::from(right), &right_key)])
            .collect();
        let fkey = match self.routine_key(function, Some(&written))? {
            Some(k) => Some(k),
            None => builtin::resolve(self, function, &written)?,
        };
        let fkey = match fkey {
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
        if crate::replay_mode::older_release() && builtin::legacy_create_was_noop(&fkey) {
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        let key = (name, left.unwrap_or_default(), right_key);
        // a shell an earlier operator's commutator or negator named is filled
        let shell = match cat.user_operator(&key) {
            Some(d) if d.function.is_empty() => true,
            Some(_) => {
                return Err(raised(
                    "42723",
                    alloc::format!("operator {} already exists", symbol(&key.0)),
                ));
            }
            None => false,
        };
        // a name written bare is in the schema a CREATE would make it in
        let commutator = s
            .commutator
            .map(|w| self.object_create_key(&w))
            .transpose()?;
        let negator = s.negator.map(|w| self.object_create_key(&w)).transpose()?;
        if negator.as_ref() == Some(&key.0) {
            return Err(raised(
                "42P13",
                String::from("operator cannot be its own negator"),
            ));
        }
        let wanted = options::Wanted::read(self, &s.options, false)?;
        let owner = String::from(self.current_role());
        // the commutator and negator not made yet are made as shells naming
        // this one back, as PostgreSQL makes them; one made already is
        // pointed back at it
        let (name, l, r) = key.clone();
        let named = [
            (commutator.clone(), (r.clone(), l.clone()), true),
            (negator.clone(), (l, r), false),
        ];
        for (other, (ol, or), is_commutator) in named {
            let Some(other) = other else { continue };
            let other_key = (other, ol, or);
            if other_key == key {
                continue;
            }
            if self.active_catalog().user_operator(&other_key).is_some() {
                self.link_back(&other_key, &name, is_commutator);
                continue;
            }
            let back = Some(name.clone());
            let def = OperatorDef {
                function: String::new(),
                commutator: back.clone().filter(|_| is_commutator),
                negator: back.filter(|_| !is_commutator),
                owner: owner.clone(),
                restrict: None,
                join: None,
                hashes: false,
                merges: false,
            };
            self.active_catalog_mut().add_user_operator(other_key, def);
        }
        let mut def = OperatorDef {
            function: fkey,
            commutator,
            negator,
            owner,
            restrict: None,
            join: None,
            hashes: false,
            merges: false,
        };
        let cat = self.active_catalog();
        let boolean = cat
            .function_by_key(&def.function)
            .is_some_and(|f| crate::system_catalog::declared_return_oid(cat, &f.returns) == 16);
        wanted.check(&def, boolean)?;
        wanted.apply(&mut def);
        if shell {
            self.active_catalog_mut().set_user_operator(key, def);
        } else {
            self.active_catalog_mut().add_user_operator(key, def);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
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
