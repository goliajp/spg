//! A text search configuration that a view, materialized view or index
//! names by a constant is bound when the object is made, as PostgreSQL
//! binds it: the constant is kept as the configuration's qualified name,
//! follows a rename or a move, and is written back bare wherever the search
//! path finds that configuration by its bare name.

use alloc::format;
use alloc::string::{String, ToString};
use core::cell::RefCell;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectStatement};
use spg_sql::namespace::{SEP, split_key};
use spg_storage::Catalog;

use super::builtin_objects::{builtin, catalog_key};
use super::ts_configs::Found;
use crate::Engine;

/// A function that takes a configuration first, and how many arguments
/// its form with one has.
const TAKES_CONFIG: [(&str, usize); 9] = [
    ("to_tsvector", 2),
    ("to_tsquery", 2),
    ("plainto_tsquery", 2),
    ("phraseto_tsquery", 2),
    ("websearch_to_tsquery", 2),
    ("ts_headline", 3),
    ("json_to_tsvector", 3),
    ("jsonb_to_tsvector", 3),
    ("ts_debug", 2),
];

/// Whether a call to `name` with `args` arguments takes a configuration first.
pub(super) fn takes_config(name: &str, args: usize) -> bool {
    (TAKES_CONFIG.iter()).any(|(n, k)| name.eq_ignore_ascii_case(n) && args == *k)
}

/// What a walk does to a text search function's leading constant.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    /// Hand it over as it is.
    Keep,
    /// Drop a `::regconfig` on it first: the function reads text the same
    /// way, and an index evaluates without the session a regconfig needs.
    Uncast,
    /// Put `::regconfig` on it, as PostgreSQL prints the argument.
    Cast,
}

fn regconfig(target: &CastTarget) -> bool {
    matches!(target, CastTarget::Named(t) if t.eq_ignore_ascii_case("regconfig"))
}

fn visit(node: &mut Expr, lead: Lead, f: &mut dyn FnMut(&mut String)) {
    match node {
        Expr::FunctionCall { name, args, .. }
            if TAKES_CONFIG
                .iter()
                .any(|(n, k)| name.eq_ignore_ascii_case(n) && args.len() == *k) =>
        {
            let first = &mut args[0];
            if lead == Lead::Uncast
                && let Expr::Cast { expr, target } = first
                && regconfig(target)
                && matches!(**expr, Expr::Literal(Literal::String(_)))
            {
                *first = (**expr).clone();
            }
            if let Expr::Literal(Literal::String(s)) = first {
                if lead == Lead::Cast {
                    // the cast node is visited next and hands the constant over
                    let lit = Expr::Literal(Literal::String(core::mem::take(s)));
                    *first = Expr::Cast {
                        expr: alloc::boxed::Box::new(lit),
                        target: CastTarget::Named(String::from("regconfig")),
                    };
                } else {
                    f(s);
                }
            }
        }
        Expr::Cast { expr, target } if regconfig(target) => {
            if let Expr::Literal(Literal::String(s)) = expr.as_mut() {
                f(s);
            }
        }
        _ => {}
    }
}

fn in_expr(e: &mut Expr, lead: Lead, f: &RefCell<&mut dyn FnMut(&mut String)>) {
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |node| {
            visit(node, lead, *f.borrow_mut());
            Ok(())
        },
        &mut |sub| {
            in_select(sub, lead, f);
            Ok(())
        },
    );
}

fn in_select(s: &mut SelectStatement, lead: Lead, f: &RefCell<&mut dyn FnMut(&mut String)>) {
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        in_expr(e, lead, f);
        Ok(())
    });
}

fn walk_expr(e: &mut Expr, lead: Lead, mut f: impl FnMut(&mut String)) {
    in_expr(e, lead, &RefCell::new(&mut f));
}

fn walk_select(s: &mut SelectStatement, lead: Lead, mut f: impl FnMut(&mut String)) {
    in_select(s, lead, &RefCell::new(&mut f));
}

/// A configuration constant as `(schema, bare)` when it is written qualified.
pub(super) fn qualified(text: &str) -> Option<(String, String)> {
    match crate::fts::split_name(text)? {
        (Some(schema), bare) => Some((schema, bare)),
        (None, _) => None,
    }
}

pub(super) fn written(schema: &str, bare: &str) -> String {
    let q = crate::eval::strings::pg_quote_ident;
    format!("{}.{}", q(schema), q(bare))
}

/// The key a configuration `bare` in `schema` has in `cat`.
pub(super) fn key_in(cat: &Catalog, schema: &str, bare: &str) -> String {
    let key = spg_sql::namespace::qualified_key(schema, bare);
    match cat.effective_database() {
        None => key,
        Some(db) => spg_sql::namespace::database_key(&db, schema, bare),
    }
}

/// Whether the bare name `bare` finds the configuration in `schema` under
/// `cat`'s search path, `pg_catalog`'s coming first.
fn visible(cat: &Catalog, schema: &str, bare: &str) -> bool {
    if builtin(cat, bare).is_some() || cat.ts_config(&catalog_key(bare)).is_some() {
        return false;
    }
    cat.effective_search_path()
        .iter()
        .find(|s| cat.ts_config(&key_in(cat, s, bare)).is_some())
        .is_some_and(|s| *s == schema)
}

/// Write each bound configuration constant in a view body the way `cat`'s
/// search path needs it, every text search function's leading constant as
/// `'…'::regconfig`.
pub(crate) fn write_configs_for_path(s: &mut SelectStatement, cat: &Catalog) {
    walk_select(s, Lead::Cast, |c| shown(cat, c));
}

/// [`write_configs_for_path`] over an index expression's source text;
/// `None` when it names no configuration.
pub(crate) fn write_expr_configs_for_path(src: &str, cat: &Catalog) -> Option<String> {
    let mut e = spg_sql::parser::parse_expression(src).ok()?;
    let mut hit = false;
    walk_expr(&mut e, Lead::Cast, |c| {
        hit = true;
        shown(cat, c);
    });
    hit.then(|| e.to_string())
}

fn shown(cat: &Catalog, c: &mut String) {
    if let Some((schema, bare)) = qualified(c)
        && visible(cat, &schema, &bare)
    {
        *c = crate::eval::strings::pg_quote_ident(&bare);
    }
}

/// `e` with its configuration constants bound the way [`Engine::bind_ts_configs`]
/// binds a stored one, against this statement's search path, so it can be
/// matched to an index key; `None` when it names none.
pub(crate) fn bound_on_path(e: &Expr) -> Option<Expr> {
    let mut names = false;
    crate::describe::walk_expr(e, &mut |n| {
        names |= match n {
            Expr::FunctionCall { name, args, .. } => TAKES_CONFIG
                .iter()
                .any(|(f, k)| name.eq_ignore_ascii_case(f) && args.len() == *k),
            Expr::Cast { target, .. } => regconfig(target),
            _ => false,
        };
    });
    if !names {
        return None;
    }
    let mut bound = e.clone();
    walk_expr(&mut bound, Lead::Uncast, |c| {
        if let Some(q) = crate::fts::names::qualified_on_path(c) {
            *c = q;
        }
    });
    Some(bound)
}

/// Each configuration constant in a view body, handed to `f` as it is.
pub(super) fn each_in_select(s: &mut SelectStatement, f: impl FnMut(&mut String)) {
    walk_select(s, Lead::Keep, f);
}

/// [`each_in_select`] over an index expression.
pub(super) fn each_in_expr(e: &mut Expr, f: impl FnMut(&mut String)) {
    walk_expr(e, Lead::Keep, f);
}

impl Engine {
    /// The configuration constant `text` finds now.
    pub(super) fn config_named_by(&self, text: &str) -> Option<Found> {
        let (schema, bare) = crate::fts::split_name(text)?;
        let name = match schema {
            Some(s) => format!("{s}{SEP}{bare}"),
            None => bare,
        };
        self.find_ts_config(&name).ok()?
    }

    /// The configuration constant `text` written as what it finds now:
    /// qualified for one made here, a built-in one by its own name.
    fn bind_config(&self, text: &mut String) {
        match self.config_named_by(text) {
            Some(Found::User(key)) => *text = written(split_key(&key).0, split_key(&key).1),
            Some(Found::Builtin(_, name)) => *text = String::from(name),
            None => {}
        }
    }

    /// Bind every configuration constant of a body being stored.
    pub(crate) fn bind_ts_configs(&self, s: &mut SelectStatement) {
        walk_select(s, Lead::Uncast, |c| self.bind_config(c));
    }

    /// [`Self::bind_ts_configs`] for an index expression.
    pub(crate) fn bind_ts_configs_in_expr(&self, e: &mut Expr) {
        walk_expr(e, Lead::Uncast, |c| self.bind_config(c));
    }
}
