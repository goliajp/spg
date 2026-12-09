//! The names an expression writes with a schema, as `ALTER SCHEMA …
//! RENAME TO` renames them: a call, a cast, an operator, the table a
//! column is qualified by, and a constant naming a relation, routine,
//! type, configuration or the schema itself. PostgreSQL 18.6 holds each
//! of them by oid in a stored expression and a SQL-standard body, a
//! constant cast to a `reg*` type or passed where one is read included.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};

use super::schema_rename_exprs::rename_name;
use super::ts_config_binding::takes_config;
use crate::default_text::printed_argument_type;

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
/// `whole`, written with `new`; a routine's or an operator's argument
/// types too, as `regprocedure` and `regoperator` read them.
fn rename_constant(text: &mut String, old: &str, new: &str, whole: bool) -> bool {
    let Some(open) = text.find('(').filter(|_| !whole && text.ends_with(')')) else {
        return rename_leading(text, old, new, whole);
    };
    let mut head = String::from(&text[..open]);
    let mut hit = rename_leading(&mut head, old, new, false);
    let mut args: Vec<String> = split_args(&text[open + 1..text.len() - 1]);
    for a in &mut args {
        hit |= rename_leading(a, old, new, false);
    }
    if hit {
        *text = format!("{head}({})", args.join(", "));
    }
    hit
}

/// The arguments of a `regprocedure` constant, split at the commas outside
/// quotes and parentheses, each trimmed.
fn split_args(list: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth, mut quoted) = (Vec::new(), String::new(), 0u32, false);
    for c in list.chars() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth = depth.saturating_sub(1),
            ',' if !quoted && depth == 0 => {
                out.push(String::from(cur.trim()));
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() || !out.is_empty() {
        out.push(String::from(cur.trim()));
    }
    out
}

/// [`rename_constant`] of a single name.
fn rename_leading(text: &mut String, old: &str, new: &str, whole: bool) -> bool {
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
            let n = args.len();
            let mut hit = false;
            for (i, a) in args.iter_mut().enumerate() {
                let Expr::Literal(Literal::String(s)) = a else {
                    continue;
                };
                // a constant is read as the reg* type every overload takes there
                let whole = (printed_argument_type(name, n, i).and_then(reg_type))
                    .or((i == 0 && takes_config(name, n)).then_some(false));
                if let Some(whole) = whole {
                    hit |= rename_constant(s, old, new, whole);
                }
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
