//! A hexadecimal or bit literal is a coercible binary string: beside a
//! character column or expression it takes that character set, so
//! `concat(c, x'41')`, `coalesce(c, x'41')` and a UNION of `c` with
//! `x'41'` answer text. Beside other literals only (`concat(x'41', x'42')`,
//! `concat('a', x'41')`), or beside a binary string that is not a literal
//! (a VARBINARY column, `cast(… as binary)`), the answer stays binary.
//! Measured on MySQL 9.7.4.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement};
use spg_storage::ColumnSchema;

use super::Scope;
use super::bytes::is_literal;
use super::kind::Kind;

/// How firmly an operand holds its character set; the lower one wins.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Hold {
    /// A column or an expression over one.
    Implicit,
    /// A literal.
    Coercible,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Charset {
    Text,
    Binary,
}

type Derived = (Hold, Charset);

/// The operands whose character sets decide the one `e` answers in.
fn operands(e: &Expr) -> Option<Vec<&Expr>> {
    match e {
        Expr::FunctionCall { name, args, .. } => match name.to_ascii_lowercase().as_str() {
            "concat" | "concat_ws" | "coalesce" | "ifnull" | "greatest" | "least" => {
                Some(args.iter().collect())
            }
            "if" => Some(args.iter().skip(1).collect()),
            _ => None,
        },
        Expr::Case {
            branches,
            else_branch,
            ..
        } => Some(
            branches
                .iter()
                .map(|(_, t)| t)
                .chain(else_branch.as_deref())
                .collect(),
        ),
        _ => None,
    }
}

fn operands_mut(e: &mut Expr) -> Vec<&mut Expr> {
    match e {
        Expr::FunctionCall { name, args, .. } => {
            let skip = usize::from(name.eq_ignore_ascii_case("if"));
            args.iter_mut().skip(skip).collect()
        }
        Expr::Case {
            branches,
            else_branch,
            ..
        } => branches
            .iter_mut()
            .map(|(_, t)| t)
            .chain(else_branch.as_deref_mut())
            .collect(),
        _ => Vec::new(),
    }
}

/// The lowest hold among `ds`, binary when a binary string holds there.
fn aggregate(ds: impl Iterator<Item = Derived>) -> Option<Derived> {
    let ds: Vec<Derived> = ds.collect();
    let hold = ds.iter().map(|d| d.0).min()?;
    let binary = ds.iter().any(|d| *d == (hold, Charset::Binary));
    Some((
        hold,
        if binary {
            Charset::Binary
        } else {
            Charset::Text
        },
    ))
}

impl Scope<'_> {
    /// `None` for an operand that is no string (a number, NULL).
    fn derived(&self, e: &Expr) -> Option<Derived> {
        if is_literal(e) {
            return Some((Hold::Coercible, Charset::Binary));
        }
        if let Some(ops) = operands(e) {
            return aggregate(ops.into_iter().filter_map(|o| self.derived(o)));
        }
        match e {
            Expr::Literal(Literal::String(_)) => return Some((Hold::Coercible, Charset::Text)),
            Expr::Collate { expr, .. } if matches!(**expr, Expr::Literal(_)) => {
                return Some((Hold::Coercible, Charset::Text));
            }
            _ => {}
        }
        if crate::eval::compiled::constant_expr(e) {
            return None;
        }
        match self.kind(e)? {
            Kind::Ordinal | Kind::Plain | Kind::Text => Some((Hold::Implicit, Charset::Text)),
            Kind::Binary | Kind::Blob => Some((Hold::Implicit, Charset::Binary)),
        }
    }

    /// The hexadecimal literals of `e`, a call that answers text, as text.
    pub(super) fn coerce_literals(&self, e: &mut Expr) {
        if operands(e).is_some() && self.derived(e).is_some_and(|d| d.1 == Charset::Text) {
            operands_mut(e).into_iter().for_each(as_text);
        }
    }

    /// A UNION's column of text and hexadecimal literals is text.
    pub(super) fn union_literals(&self, s: &mut SelectStatement) {
        if s.unions.is_empty() {
            return;
        }
        let mut arms: Vec<(Cow<'_, [ColumnSchema]>, &mut Vec<SelectItem>)> = Vec::new();
        let cols = self.columns_of(s, self.ctes);
        arms.push((cols, &mut s.items));
        for (_, u) in &mut s.unions {
            let cols = self.columns_of(u, self.ctes);
            arms.push((cols, &mut u.items));
        }
        let width = arms.iter().map(|(_, items)| items.len()).max().unwrap_or(0);
        for at in 0..width {
            let text = aggregate(arms.iter().filter_map(|(cols, items)| {
                let Some(SelectItem::Expr { expr, .. }) = items.get(at) else {
                    return None;
                };
                Scope { cols, ..*self }.derived(expr)
            }))
            .is_some_and(|d| d.1 == Charset::Text);
            if !text {
                continue;
            }
            for (_, items) in &mut arms {
                if let Some(SelectItem::Expr { expr, .. }) = items.get_mut(at) {
                    as_text(expr);
                }
            }
        }
    }
}

/// A hexadecimal literal, or one inside a call made of constants, as the
/// text its bytes are. Bytes that are no UTF-8 stay binary.
fn as_text(e: &mut Expr) {
    if is_literal(e) {
        if let Expr::Cast { expr, .. } = &*e
            && let Expr::Literal(Literal::String(hex)) = &**expr
            && let Ok(bytes) = crate::conversions::decode_bytea_literal(hex)
            && let Ok(s) = alloc::string::String::from_utf8(bytes)
        {
            *e = Expr::Literal(Literal::String(s));
        }
        return;
    }
    let literals =
        operands(e).is_some_and(|ops| ops.iter().all(|o| crate::eval::compiled::constant_expr(o)));
    if literals {
        operands_mut(e).into_iter().for_each(as_text);
    }
}
