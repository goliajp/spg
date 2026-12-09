//! The names an expression writes with a schema, as `ALTER SCHEMA …
//! RENAME TO` renames them: a call, a cast, an operator, the table a
//! column is qualified by, and a constant naming a relation, routine,
//! type, configuration or the schema itself. PostgreSQL 18.6 holds each
//! of them by oid in a stored expression and a SQL-standard body, a
//! constant cast to a `reg*` type or passed where one is read included.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr, Literal};

use super::schema_rename_exprs::rename_name;
use super::ts_config_binding::takes_config;

/// The `reg*` types a constant naming an object is read as, and whether
/// the constant is a schema's name rather than a name in one.
const REG_TYPES: [(&str, bool); 10] = [
    ("regclass", false),
    ("regproc", false),
    ("regprocedure", false),
    ("regtype", false),
    ("regoper", false),
    ("regoperator", false),
    ("regconfig", false),
    ("regdictionary", false),
    ("regcollation", false),
    ("regnamespace", true),
];

/// Functions whose first argument is read as a `regclass`.
const READS_SEQUENCE: [&str; 3] = ["nextval", "currval", "setval"];

/// The identifier `text` starts with, as SQL reads it, and what follows.
fn leading_ident(text: &str) -> Option<(String, &str)> {
    let Some(quoted) = text.strip_prefix('"') else {
        let end = text.find('.').unwrap_or(text.len());
        return Some((text[..end].to_ascii_lowercase(), &text[end..]));
    };
    let mut ident = String::new();
    let mut chars = quoted.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c != '"' {
            ident.push(c);
        } else if chars.next_if(|(_, n)| *n == '"').is_some() {
            ident.push('"');
        } else {
            return Some((ident, &quoted[i + 1..]));
        }
    }
    None
}

/// A constant naming an object in schema `old`, or `old` itself when
/// `whole`, written with `new`.
fn rename_constant(text: &mut String, old: &str, new: &str, whole: bool) -> bool {
    let Some((schema, rest)) = leading_ident(text) else {
        return false;
    };
    let fits = if whole {
        rest.is_empty()
    } else {
        rest.starts_with('.')
    };
    if schema != old || !fits {
        return false;
    }
    *text = format!("{}{rest}", spg_sql::keywords::quote(new));
    true
}

fn reg_type(target: &str) -> Option<bool> {
    (REG_TYPES.iter())
        .find(|(t, _)| target.eq_ignore_ascii_case(t))
        .map(|(_, whole)| *whole)
}

/// `n` with what it names in schema `old` named in `new`; each node is
/// handed over once, and a name is not renamed twice.
pub(super) fn rename_schema_in_node(n: &mut Expr, old: &str, new: &str) -> bool {
    match n {
        Expr::FunctionCall { name, args, .. } => {
            let reads = READS_SEQUENCE.iter().any(|f| name.eq_ignore_ascii_case(f))
                || takes_config(name, args.len());
            let mut hit = false;
            if reads && let Some(Expr::Literal(Literal::String(s))) = args.first_mut() {
                hit = rename_constant(s, old, new, false);
            }
            rename_name(name, old, new) || hit
        }
        Expr::Cast { expr, target } => {
            let whole = match &*target {
                CastTarget::RegClass | CastTarget::RegType => Some(false),
                CastTarget::Named(t) => reg_type(t),
                _ => None,
            };
            let mut hit = false;
            if let Some(whole) = whole
                && let Expr::Literal(Literal::String(s)) = expr.as_mut()
            {
                hit = rename_constant(s, old, new, whole);
            }
            let named = match target {
                CastTarget::Named(t) => rename_name(t, old, new),
                _ => false,
            };
            named || hit
        }
        Expr::UserOperator { name, .. } => rename_name(name, old, new),
        Expr::Column(c) => (c.qualifier.as_mut()).is_some_and(|q| rename_name(q, old, new)),
        _ => false,
    }
}
