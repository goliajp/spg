//! What a body's references to its routine's parameters are read as, and
//! where such a reference is certain to be the parameter.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CallSyntax, CreateFunctionStatement, Expr, FunctionArgMode, SelectStatement, Statement,
};
use spg_storage::Catalog;

use crate::EngineError;
use crate::operand_types::constant_calls;

/// Where an expression of a body's statement stands.
pub(super) struct Place<'a> {
    /// each parameter as a typed NULL, with its name
    pub args: &'a [(Option<String>, Expr)],
    /// the columns of the statement's own tables: such a name stays a column
    pub scope: &'a [String],
    /// whether nothing here or outside it brings a column: a reference to
    /// a parameter is then the parameter, as PostgreSQL reads it
    pub sure: bool,
    pub cat: &'a Catalog,
    /// the parameter names replaced where that is not so, and `"$"` for a `$n`
    pub doubted: &'a core::cell::RefCell<Vec<String>>,
}

/// The column names the statement's own tables bring.
pub(super) fn statement_columns(cat: &Catalog, stmt: &Statement) -> Vec<String> {
    let table = |name: &str| {
        cat.get(name)
            .map(|t| {
                t.schema()
                    .columns
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    match stmt {
        Statement::Select(q) => crate::select::from_columns(cat, q)
            .iter()
            .map(|c| c.name.clone())
            .collect(),
        Statement::Insert(i) => table(&i.table),
        Statement::Update(u) => table(&u.table),
        Statement::Delete(d) => table(&d.table),
        _ => Vec::new(),
    }
}

/// Whether a reference to a parameter of `s` in `stmt`'s own level is the
/// parameter: a SELECT that brings no column, in a routine whose `$n` and
/// names PostgreSQL numbers and reads as this does.
pub(super) fn judged(s: &CreateFunctionStatement, stmt: &Statement) -> bool {
    let names: Vec<&String> = s.args.iter().filter_map(|a| a.name.as_ref()).collect();
    let twice = (names.iter().enumerate())
        .any(|(i, n)| names[..i].iter().any(|m| m.eq_ignore_ascii_case(n)));
    let outs = s.args.iter().any(|a| a.mode == FunctionArgMode::Out);
    !outs && !twice && matches!(stmt, Statement::Select(q) if bare(q))
}

/// Whether `q` brings no column to its expressions, nor shares its walk
/// with a query that does.
fn bare(q: &SelectStatement) -> bool {
    q.from.is_none() && q.ctes.is_empty() && q.unions.is_empty()
}

/// What `n` is replaced by where it reads a parameter: a `$n` (when
/// `dollars`), or a bare name no column in `scope` has.
pub(super) fn as_parameter<'a>(
    n: &Expr,
    args: &'a [(Option<String>, Expr)],
    scope: &[String],
    dollars: bool,
) -> Option<&'a Expr> {
    match n {
        Expr::Placeholder(k) if dollars => {
            args.get(usize::from(*k).wrapping_sub(1)).map(|(_, v)| v)
        }
        Expr::Column(c)
            if c.qualifier.is_none() && !scope.iter().any(|s| s.eq_ignore_ascii_case(&c.name)) =>
        {
            args.iter()
                .find(|(name, _)| {
                    name.as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(&c.name))
                })
                .map(|(_, v)| v)
        }
        _ => None,
    }
}

/// `e` with each reference to a parameter replaced. A call refused only for
/// a reference that may be a column is left to run as the built-in.
pub(super) fn bind_args(e: &mut Expr, at: &Place<'_>) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            if let Expr::FunctionCall { args, .. } = n {
                let mut doubt = false;
                for a in args {
                    let Some(v) = as_parameter(a, at.args, at.scope, true) else {
                        continue;
                    };
                    if !at.sure {
                        doubt = true;
                        at.doubted.borrow_mut().push(match a {
                            Expr::Column(c) => c.name.clone(),
                            _ => String::from("$"),
                        });
                    }
                    *a = v.clone();
                }
                if doubt
                    && constant_calls::refusal(n, at.cat).is_some()
                    && let Expr::FunctionCall { syntax, .. } = n
                {
                    *syntax = CallSyntax::Catalog;
                }
            }
            if let Some(v) = as_parameter(n, at.args, at.scope, true) {
                *n = v.clone();
            }
            Ok(())
        },
        &mut |sub| {
            let inside = Place {
                sure: at.sure && bare(sub),
                ..*at
            };
            crate::substitute::walk_select_exprs_mut(sub, &mut |x| bind_args(x, &inside))
        },
    )
}
