//! A publication's row filter, checked as PostgreSQL checks it: its
//! references resolve against the table, it is Boolean, and it is a
//! simple expression — columns, constants, built-in operators and types,
//! immutable built-in functions.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SrcToken, UnOp};
use spg_sql::element_position::Element;
use spg_storage::{DataType, TableSchema};

use super::{detailed, raised};
use crate::{Engine, EngineError};

pub(super) const SYSTEM_COLUMNS: [&str; 6] = ["ctid", "xmin", "xmax", "cmin", "cmax", "tableoid"];

const NOT_SIMPLE: &str = "Only columns, constants, built-in operators, built-in data types, \
                          built-in collations, and immutable built-in functions are allowed.";
const MUTABLE: &str = "User-defined or built-in mutable functions are not allowed.";

/// Where each node of the filter starts: the nth token spelt like its
/// first word, counted from the filter's opening.
struct Words {
    seen: BTreeMap<String, usize>,
}

impl Words {
    fn note(&mut self, word: String) {
        *self.seen.entry(word).or_default() += 1;
    }

    fn at(&self, from: SrcToken, e: &Expr) -> Option<Element> {
        let word = lead_word(e)?;
        let nth = self.seen.get(&word).copied().unwrap_or(0);
        Some(Element::Word {
            from: from.index()?,
            word,
            nth,
        })
    }
}

fn located(at: Option<Element>, inner: EngineError) -> EngineError {
    match at {
        Some(at) => EngineError::Located {
            at,
            inner: Box::new(inner),
        },
        None => inner,
    }
}

/// The word a node's own token is spelt with, if it has one.
fn own_word(e: &Expr) -> Option<String> {
    Some(match e {
        Expr::Column(c) => c.name.to_ascii_lowercase(),
        // `count(*)` is parsed as `count_star`
        Expr::FunctionCall { name, .. } if name == "count_star" => String::from("count"),
        Expr::FunctionCall { name, .. } | Expr::WindowFunction { name, .. } => {
            spg_sql::namespace::bare_of(name).to_ascii_lowercase()
        }
        Expr::Placeholder(n) => alloc::format!("${n}"),
        Expr::Literal(Literal::Integer(n)) => n.to_string(),
        Expr::Unary { op: UnOp::Not, .. } => String::from("not"),
        Expr::Case { .. } => String::from("case"),
        Expr::Array(_) => String::from("array"),
        Expr::Exists { .. } => String::from("exists"),
        Expr::Extract { .. } => String::from("extract"),
        _ => return None,
    })
}

/// The first word of a node in the text.
fn lead_word(e: &Expr) -> Option<String> {
    if let Expr::Column(c) = e
        && let Some(q) = &c.qualifier
    {
        return Some(q.to_ascii_lowercase());
    }
    own_word(e).or_else(|| children(e).first().and_then(|c| lead_word(c)))
}

/// A node's operands, in the order they are written.
fn children(e: &Expr) -> Vec<&Expr> {
    let mut out: Vec<&Expr> = Vec::new();
    match e {
        Expr::Literal(_) | Expr::Column(_) | Expr::Placeholder(_) => {}
        Expr::ScalarSubquery(_) | Expr::Exists { .. } => {}
        Expr::UserOperator { left, right, .. } => {
            out.extend(left.as_deref());
            out.push(right);
        }
        Expr::Collate { expr, .. }
        | Expr::NamedArg { expr, .. }
        | Expr::Variadic(expr)
        | Expr::Unary { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::FieldAccess { base: expr, .. }
        | Expr::IsNull { expr, .. }
        | Expr::BoolTest { expr, .. }
        | Expr::InSubquery { expr, .. }
        | Expr::Extract { source: expr, .. } => out.push(expr),
        Expr::Binary { lhs, rhs, .. } => out.extend([&**lhs, &**rhs]),
        Expr::Like { expr, pattern, .. } => out.extend([&**expr, &**pattern]),
        Expr::FunctionCall { args, .. } | Expr::Array(args) => out.extend(args),
        Expr::WindowFunction { args, .. } => out.extend(args),
        Expr::AggregateOrdered { call, .. } => out.push(call),
        Expr::RowInSubquery { row, .. } | Expr::RowCmpSubquery { row, .. } => out.extend(row),
        Expr::InList { expr, list, .. } => {
            out.push(expr);
            out.extend(list);
        }
        Expr::ArraySubscript { target, index } => out.extend([&**target, &**index]),
        Expr::ArraySlice { target, lo, hi } => {
            out.push(target);
            out.extend(lo.as_deref());
            out.extend(hi.as_deref());
        }
        Expr::AnyAll { expr, array, .. } => out.extend([&**expr, &**array]),
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            out.extend(operand.as_deref());
            for (when, then) in branches {
                out.extend([when, then]);
            }
            out.extend(else_branch.as_deref());
        }
    }
    out
}

/// Every node, parents before children, in the order they are written.
fn walk<'a>(
    e: &'a Expr,
    words: &mut Words,
    visit: &mut impl FnMut(&'a Expr, &Words) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    visit(e, words)?;
    if let Expr::Column(c) = e
        && let Some(q) = &c.qualifier
    {
        words.note(q.to_ascii_lowercase());
    }
    if let Some(w) = own_word(e) {
        words.note(w);
    }
    for c in children(e) {
        walk(c, words, visit)?;
    }
    Ok(())
}

fn texty(t: DataType) -> bool {
    matches!(t, DataType::Text | DataType::Varchar(_) | DataType::Char(_))
}

/// Whether PostgreSQL converts `from` to `to` through the types' text
/// forms (it has no cast function or binary coercion between them).
fn through_text(from: DataType, to: DataType) -> bool {
    use DataType as D;
    match (texty(from), texty(to)) {
        (true, false) => !matches!(to, D::Name | D::RegClass | D::Char1 | D::Xml),
        (false, true) => !matches!(
            from,
            D::Name | D::Char1 | D::Bool | D::Inet | D::Cidr | D::Xml
        ),
        _ => false,
    }
}

fn cast_type(target: &CastTarget) -> Option<DataType> {
    match target {
        CastTarget::Text => Some(DataType::Text),
        CastTarget::Int => Some(DataType::Int),
        CastTarget::BigInt => Some(DataType::BigInt),
        CastTarget::Float => Some(DataType::Float),
        CastTarget::Bool => Some(DataType::Bool),
        CastTarget::Named(n) => crate::conversions::type_name_to_data_type(n),
        _ => None,
    }
}

impl Engine {
    /// The stored source of `filter` on table `t`, or PostgreSQL's error.
    pub(super) fn checked_row_filter(
        &self,
        t: &TableSchema,
        filter: &Expr,
        from: SrcToken,
    ) -> Result<String, EngineError> {
        let relname = spg_sql::namespace::relname(&t.name);
        let has_column = |n: &str| t.columns.iter().any(|c| c.name == n);
        let cat = self.active_catalog();
        let mut words = Words {
            seen: BTreeMap::new(),
        };
        // what parse analysis refuses
        walk(filter, &mut words, &mut |e, words| {
            let fail = |inner| Err(located(words.at(from, e), inner));
            match e {
                Expr::Column(c) => {
                    if let Some(q) = c.qualifier.as_deref().filter(|q| *q != relname) {
                        let msg = alloc::format!("missing FROM-clause entry for table \"{q}\"");
                        return fail(raised("42P01", msg));
                    }
                    if !has_column(&c.name) && !SYSTEM_COLUMNS.contains(&c.name.as_str()) {
                        let msg = alloc::format!("column \"{}\" does not exist", c.name);
                        return fail(raised("42703", msg));
                    }
                }
                Expr::Placeholder(n) => {
                    return fail(raised(
                        "42P02",
                        alloc::format!("there is no parameter ${n}"),
                    ));
                }
                Expr::WindowFunction { .. } => {
                    let msg = String::from("window functions are not allowed in WHERE");
                    return fail(raised("42P20", msg));
                }
                Expr::AggregateOrdered { .. } => {
                    let msg = String::from("aggregate functions are not allowed in WHERE");
                    return fail(raised("42803", msg));
                }
                Expr::FunctionCall { name, .. }
                    if crate::aggregate::is_aggregate_name(name)
                        || !cat.aggregates_on_path(name).is_empty() =>
                {
                    let msg = String::from("aggregate functions are not allowed in WHERE");
                    return fail(raised("42803", msg));
                }
                _ => {}
            }
            Ok(())
        })?;
        if let Some(ty) = crate::describe::describe_expr_type(filter, &t.columns)
            && ty != DataType::Bool
        {
            let msg = alloc::format!(
                "argument of PUBLICATION WHERE must be type boolean, not type {}",
                crate::conversions::pg_type_name_for_error(ty)
            );
            let at = from.index().map(|from| Element::Word {
                from,
                word: lead_word(filter).unwrap_or_default(),
                nth: 0,
            });
            return Err(located(at, raised("42804", msg)));
        }
        // what a row filter may hold
        let mut words = Words {
            seen: BTreeMap::new(),
        };
        walk(filter, &mut words, &mut |e, words| {
            let detail = match e {
                Expr::Column(c) if SYSTEM_COLUMNS.contains(&c.name.as_str()) => {
                    Some("System columns are not allowed.")
                }
                Expr::Column(c) => t
                    .columns
                    .iter()
                    .find(|col| col.name == c.name)
                    .filter(|col| {
                        col.user_enum_type.is_some()
                            || col.user_domain_type.is_some()
                            || col.user_composite_type.is_some()
                    })
                    .map(|_| "User-defined types are not allowed."),
                Expr::UserOperator { .. } => Some("User-defined operators are not allowed."),
                Expr::ScalarSubquery(_)
                | Expr::Exists { .. }
                | Expr::InSubquery { .. }
                | Expr::RowInSubquery { .. }
                | Expr::RowCmpSubquery { .. }
                | Expr::FieldAccess { .. }
                | Expr::ArraySubscript { .. }
                | Expr::ArraySlice { .. } => Some(NOT_SIMPLE),
                Expr::Cast { expr, target } => {
                    let from = match &**expr {
                        Expr::Literal(Literal::String(_)) => None,
                        inner => crate::describe::describe_expr_type(inner, &t.columns),
                    };
                    match (from, cast_type(target)) {
                        (Some(from), Some(to)) if through_text(from, to) => Some(NOT_SIMPLE),
                        _ => None,
                    }
                }
                Expr::Collate { collation, .. } => cat
                    .collations()
                    .any(|c| spg_sql::namespace::bare_of(&c.key) == collation)
                    .then_some("User-defined collations are not allowed."),
                Expr::FunctionCall { name, .. }
                    if !cat.functions_on_path(name).is_empty()
                        || crate::mutable_builtins::is_mutable_builtin(
                            spg_sql::namespace::bare_of(name),
                        ) =>
                {
                    Some(MUTABLE)
                }
                _ => None,
            };
            match detail {
                Some(d) => Err(located(
                    words.at(from, e),
                    detailed(
                        raised(
                            "0A000",
                            String::from("invalid publication WHERE expression"),
                        ),
                        d,
                    ),
                )),
                None => Ok(()),
            }
        })?;
        // stored as PostgreSQL deparses it: its columns are the table's
        let mut stored = filter.clone();
        let _ = stored.for_each_node_mut::<core::convert::Infallible>(
            &mut |node| {
                if let Expr::Column(c) = node {
                    c.qualifier = None;
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
        Ok(stored.to_string())
    }
}
