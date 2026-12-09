//! A view binds the user functions it calls and the user types it casts to
//! when it is made, as PostgreSQL 18.6 does: a call or cast is kept with
//! its schema, so the view reads the same objects under any search path,
//! follows a function's rename or move, and is written back bare wherever
//! the path finds that same object by its bare name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, SelectStatement, Statement};
use spg_sql::namespace::{bare_of, is_qualified, schema_of};
use spg_storage::{Catalog, FunctionDef};

use crate::Engine;

pub(super) fn each_node(s: &mut SelectStatement, f: &mut dyn FnMut(&mut Expr)) {
    walk(s, &core::cell::RefCell::new(f));
}

fn walk(s: &mut SelectStatement, f: &core::cell::RefCell<&mut dyn FnMut(&mut Expr)>) {
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
            &mut |n| {
                (*f.borrow_mut())(n);
                Ok(())
            },
            &mut |sub| {
                walk(sub, f);
                Ok(())
            },
        );
        Ok(())
    });
}

/// [`each_node`], and each FROM-position call as the expression it stands for.
fn each_call(s: &mut SelectStatement, f: &mut dyn FnMut(&mut Expr)) {
    each_node(s, f);
    let _ = crate::from_call_args::each_call_mut(s, &mut |call| {
        let mut e = Expr::FunctionCall {
            syntax: spg_sql::ast::CallSyntax::Written,
            name: core::mem::take(&mut call.0),
            args: core::mem::take(&mut call.1),
        };
        f(&mut e);
        if let Expr::FunctionCall { name, args, .. } = e {
            *call = (name, args);
        }
        Ok(())
    });
}

fn arity(f: &FunctionDef) -> usize {
    spg_storage::signature::identity_types(&f.args_repr).len()
}

/// The user function a bare call reaches: the one of its arity on the path,
/// or among several the one declared with the arguments' own types. A name
/// a built-in function also has is settled by the arguments' types alone,
/// in `convert_select`.
fn user_call<'c>(cat: &'c Catalog, name: &str, args: &[Expr]) -> Option<&'c FunctionDef> {
    if crate::default_text::builtin_procs::is_name(name) {
        return None;
    }
    let all = cat.functions_on_path(name);
    let candidates: Vec<&FunctionDef> =
        all.into_iter().filter(|f| arity(f) == args.len()).collect();
    match candidates.as_slice() {
        [one] => Some(one),
        many => many.iter().copied().find(|f| {
            let declared = spg_storage::signature::identity_types(&f.args_repr);
            declared.iter().zip(args).all(|(d, a)| {
                let dt = crate::conversions::type_name_to_data_type(d);
                dt.is_some() && crate::describe::describe_expr_type(a, &[]) == dt
            })
        }),
    }
}

/// The user type a bare cast target names, by key; a built-in type's name
/// is left as it is.
fn user_type(cat: &Catalog, ty: &str) -> Option<String> {
    if crate::conversions::regtype_name_to_oid(ty).is_some() {
        return None;
    }
    cat.user_type_key(ty)
}

/// A cast target as the type it names and its array suffix: the parser
/// writes `mood[]` as `mood_array`, unless a type has that very name.
pub(super) fn element_of<'t>(cat: &Catalog, ty: &'t str) -> (&'t str, &'static str) {
    match ty.strip_suffix("_array").or_else(|| ty.strip_suffix("[]")) {
        Some(base) if user_type(cat, ty).is_none() => (base, "[]"),
        _ => (ty, ""),
    }
}

/// Bind each bare call to a user function and each cast to a user type in
/// a view body being stored.
pub(crate) fn bind_routines(s: &mut SelectStatement, cat: &Catalog) {
    crate::info_schema_calls::bind_select(cat, s);
    crate::default_text::user_call_args::convert_select(s, &[], cat);
    each_call(s, &mut |n| bind_node(n, cat));
    super::view_operators::bind_operators(s, cat);
}

/// Bind `n` when it is a bare call to a user function, a cast to a user
/// type or a sequence's name.
pub(super) fn bind_node(n: &mut Expr, cat: &Catalog) {
    crate::sequence::names::bind_node(n, cat);
    match n {
        Expr::FunctionCall { name, args, .. } if !is_qualified(name) => {
            if let Some(f) = user_call(cat, name, args) {
                *name = f.written_name();
            }
        }
        Expr::Cast {
            target: CastTarget::Named(ty),
            ..
        } if !is_qualified(ty) => {
            let (base, array) = element_of(cat, ty);
            if let Some(key) = user_type(cat, base) {
                let array = if array.is_empty() { "" } else { "_array" };
                *ty = alloc::format!("{}{array}", spg_sql::namespace::written_key(&key));
            }
        }
        _ => {}
    }
}

/// Write each bound call and cast of a view body bare where `cat`'s search
/// path finds the same function or type by its bare name.
pub(crate) fn write_routines_for_path(s: &mut SelectStatement, cat: &Catalog) {
    each_call(s, &mut |n| write_node(n, cat));
    crate::default_text::user_call_args::write_calls(s, cat);
    super::view_operators::write_operators_for_path(s, cat);
    write_extension_names(s, cat);
}

/// What an extension brings, written for the path (see `extension_names`),
/// each SELECT's operands typed by the tables it reads.
fn write_extension_names(s: &mut SelectStatement, cat: &Catalog) {
    let cols = crate::user_operators::extension_spelling::from_columns(cat, s);
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
            &mut |n| {
                super::extension_names::write_node(n, cat, &cols);
                Ok(())
            },
            &mut |sub| {
                write_extension_names(sub, cat);
                Ok(())
            },
        );
        Ok(())
    });
}

/// Write `n` bare when it is a bound call or cast `cat`'s path reaches.
pub(super) fn write_node(n: &mut Expr, cat: &Catalog) {
    crate::sequence::names::write_node(n, cat);
    match n {
        Expr::FunctionCall { name, args, .. } if is_qualified(name) => {
            let (schema, bare) = (schema_of(name), bare_of(name));
            let reached = crate::default_text::user_call_args::reached_def(cat, bare, args)
                .or_else(|| {
                    (cat.functions_on_path(bare).into_iter()).find(|f| arity(f) == args.len())
                });
            if !crate::default_text::builtin_procs::is_name(bare)
                && reached.is_some_and(|f| f.schema() == schema)
            {
                *name = String::from(bare);
            }
        }
        Expr::Cast {
            target: CastTarget::Named(ty),
            ..
        } if is_qualified(ty) => {
            let (base, array) = element_of(cat, ty);
            let key = spg_sql::namespace::qualified_key(schema_of(base), bare_of(base));
            let key = cat.in_this_database(&key);
            if user_type(cat, bare_of(base)).is_some_and(|k| k == key.as_ref()) {
                let array = if array.is_empty() { "" } else { "_array" };
                *ty = alloc::format!("{}{array}", bare_of(base));
            }
        }
        _ => {}
    }
}

impl Engine {
    /// Before function `fkey` is renamed to `name` in `schema`, the view
    /// bodies whose calls reach it, rewritten to call it there; the caller
    /// stores them once the function has moved.
    pub(crate) fn views_calling_renamed(
        &self,
        fkey: &str,
        schema: &str,
        name: &str,
    ) -> Vec<(String, String, bool)> {
        let cat = self.active_catalog();
        let to = spg_sql::namespace::written_key(&spg_sql::namespace::qualified_key(schema, name));
        let views = cat.views_all().iter().map(|(k, d)| (k, &d.body, false));
        let matviews = cat.materialized_views().iter().map(|(k, b)| (k, b, true));
        let mut out = Vec::new();
        for (view, body, materialized) in views.chain(matviews) {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(body)
            else {
                continue;
            };
            let mut hit = false;
            each_call(&mut sel, &mut |n| {
                if let Expr::FunctionCall { name, args, .. } = n
                    && is_qualified(name)
                    && self.call_resolves_to(name, args, fkey)
                {
                    name.clone_from(&to);
                    hit = true;
                }
            });
            if hit {
                out.push((
                    view.clone(),
                    alloc::format!("{}", Statement::Select(sel)),
                    materialized,
                ));
            }
        }
        out
    }

    /// The views and materialized views casting to user type `key`, with
    /// each body rewritten to cast to the type keyed `to` instead when given.
    pub(crate) fn views_casting_to(
        &self,
        key: &str,
        to: Option<&str>,
    ) -> Vec<(String, String, bool)> {
        let cat = self.active_catalog();
        let to = to.map(spg_sql::namespace::written_key);
        let views = cat.views_all().iter().map(|(k, d)| (k, &d.body, false));
        let matviews = cat.materialized_views().iter().map(|(k, b)| (k, b, true));
        let mut out = Vec::new();
        for (view, body, materialized) in views.chain(matviews) {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(body)
            else {
                continue;
            };
            let mut hit = false;
            each_node(&mut sel, &mut |n| {
                if let Expr::Cast {
                    target: CastTarget::Named(ty),
                    ..
                } = n
                {
                    let (base, array) = element_of(cat, ty);
                    let array = if array.is_empty() { "" } else { "_array" };
                    let written = spg_sql::namespace::qualified_key(schema_of(base), bare_of(base));
                    // a type named in this database's body, its key carrying the database
                    let names = written == key || cat.user_type_key(base).as_deref() == Some(key);
                    if is_qualified(base) && names {
                        hit = true;
                        if let Some(to) = &to {
                            *ty = alloc::format!("{to}{array}");
                        }
                    }
                }
            });
            if hit {
                out.push((
                    view.clone(),
                    alloc::format!("{}", Statement::Select(sel)),
                    materialized,
                ));
            }
        }
        out
    }

    /// Store view bodies [`Self::views_calling_renamed`] rewrote.
    pub(crate) fn store_view_bodies(&mut self, bodies: Vec<(String, String, bool)>) {
        let cat = self.active_catalog_mut();
        for (view, body, materialized) in bodies {
            if materialized {
                cat.set_materialized_view_body(&view, body);
            } else {
                cat.set_view_body(&view, body);
            }
        }
    }
}

impl Engine {
    /// USAGE on the built-in type of each column a view makes, then on each type its query casts
    /// to, wherever the cast is: PostgreSQL 18.6 refuses `CREATE VIEW v AS SELECT 1 WHERE
    /// NULL::e IS NULL` for a role without USAGE on `e`, though the same query runs, and CREATE
    /// TABLE AS checks only the columns it makes.
    pub(crate) fn require_view_type_usage(
        &self,
        body: &SelectStatement,
        columns: &[(String, spg_storage::DataType)],
    ) -> Result<(), crate::EngineError> {
        for (_, ty) in columns {
            self.require_data_type_usage(*ty)?;
        }
        let mut sel = body.clone();
        let mut written = Vec::new();
        each_node(&mut sel, &mut |n| {
            if let Expr::Cast {
                target: CastTarget::Named(ty),
                ..
            } = n
            {
                written.push(ty.clone());
            }
        });
        let cat = self.active_catalog();
        written
            .iter()
            .try_for_each(|t| self.require_written_type_usage(element_of(cat, t).0))
    }
}
