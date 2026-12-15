//! Where MySQL reads a string column as a number, cast it to DOUBLE before
//! the statement is planned.
//!
//! Measured on MySQL 9.7. A TEXT or BLOB column read so warns of nothing
//! (`x + 0` over `'a'` is 0), where a VARCHAR, VARBINARY or an expression
//! warns 1292 of what its leading number leaves. A binary string is read by
//! its characters (`w + 0` over `'4z'` is 4), where a hexadecimal literal is
//! the number its bytes are. A numeric aggregate reads any string so, and
//! so does an IN list of numbers or a `<=>` beside one; PostgreSQL has neither.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Cte, CteBody, Expr, SelectItem, SelectStatement, UnOp};
use spg_sql::lexer::Dialect;
use spg_storage::{Catalog, ColumnSchema, DataType};

pub(crate) mod bytes;
mod coercible;
mod hex_shared;
pub(crate) mod hex_truths;
mod kind;
mod literals;
mod picks;
mod row_pairs;
mod statements;
mod truths;
pub(crate) mod years;
mod zerofill;

pub use hex_truths::{mysql_located_text, mysql_logged_text};
pub(crate) use kind::{BYTES_SHOWN, QUIET_DOUBLE};
pub use row_pairs::MysqlRowParam;

/// The pre-pass: ZEROFILL columns read as strings padded, then strings
/// read as numbers cast.
pub(crate) fn rewrite(
    stmt: &mut spg_sql::ast::Statement,
    cat: &Catalog,
    dialect: Dialect,
    params: &[MysqlRowParam<'_>],
    bind_projected_rows: bool,
) {
    zerofill::rewrite(stmt, cat, dialect);
    statements::rewrite(stmt, cat, params, bind_projected_rows);
}

use kind::{Kind, as_double, wrap};

#[derive(Clone, Copy)]
struct Scope<'a> {
    cat: &'a Catalog,
    cols: &'a [ColumnSchema],
    /// How many of `cols`, from the first, are the statement's own FROM's.
    own: usize,
    ctes: &'a [Cte],
    params: &'a [MysqlRowParam<'a>],
    at: &'a hex_truths::Wide,
}

impl<'a> Scope<'a> {
    /// The columns of the FROM of `s`, then this scope's.
    fn columns_of(&self, s: &SelectStatement, ctes: &[Cte]) -> Cow<'a, [ColumnSchema]> {
        let refs: Vec<&Cte> = ctes.iter().collect();
        crate::describe::columns::in_scope(s, self.cat, self.cols, &|t| {
            statements::item_columns(self.cat, t, &refs)
        })
    }
}

impl Scope<'_> {
    fn kind(&self, e: &Expr) -> Option<Kind> {
        if let Expr::Column(c) = e {
            let col = crate::describe::columns::column(self.cols, c)?;
            return match col.ty {
                _ if col.inline_enum_variants.is_some() || col.inline_set_variants.is_some() => {
                    Some(Kind::Ordinal)
                }
                DataType::Text => Some(Kind::Text),
                DataType::Varchar(_) | DataType::Char(_) => Some(Kind::Plain),
                DataType::Bytes if col.mysql_binary.is_some() => Some(Kind::Binary),
                DataType::Bytes => Some(Kind::Blob),
                _ => None,
            };
        }
        if bytes::made(e) {
            return Some(Kind::Binary);
        }
        if let Some(k) = self.joined(e) {
            return Some(k);
        }
        match crate::describe::describe_expr_type(e, self.cols)? {
            DataType::Text | DataType::Varchar(_) | DataType::Char(_) => Some(Kind::Plain),
            // a literal (`x'31'`) is the number its bytes are
            DataType::Bytes if !bytes::is_literal(e) => Some(Kind::Binary),
            _ => None,
        }
    }

    fn is_number(&self, e: &Expr) -> bool {
        crate::describe::describe_expr_type(e, self.cols)
            .is_some_and(|t| t == DataType::Bool || crate::eval::is_numeric_type(t))
    }

    /// `e`, a column evaluation would not read as MySQL does, as a DOUBLE.
    fn read_column(&self, e: &mut Expr) {
        self.year(e);
        if let Some(k) = self.kind(e).filter(|k| *k != Kind::Plain) {
            as_double(e, k);
        }
    }

    /// `e`, any string, as a DOUBLE.
    fn read_string(&self, e: &mut Expr) {
        if let Some(k) = self.kind(e) {
            as_double(e, k);
        }
    }

    /// `e` where a truth value is taken.
    fn truth(&self, e: &mut Expr) {
        self.read_column(e);
        self.rewrite(e);
    }

    fn binary(&self, lhs: &mut Expr, op: BinOp, rhs: &mut Expr) {
        if let Some(pairs) = crate::row_compare::pairs_mut(op, lhs, rhs) {
            return pairs.for_each(|(l, r)| self.row_pair(l, op, r));
        }
        self.read_dates(lhs, rhs);
        self.years(lhs, op, rhs);
        // arithmetic reads an ENUM or SET column itself
        let read = |e: &mut Expr| {
            if !crate::eval::is_mysql_numeric_binop(op) || self.kind(e) != Some(Kind::Ordinal) {
                self.read_column(e);
            }
        };
        match op {
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Mod
            | BinOp::IntDiv
            | BinOp::And
            | BinOp::Or
            | BinOp::LogicalXor => {
                read(lhs);
                read(rhs);
            }
            BinOp::IsDistinctFrom | BinOp::IsNotDistinctFrom => {
                if self.is_number(rhs) {
                    self.read_string(lhs);
                } else if self.is_number(lhs) {
                    self.read_string(rhs);
                }
            }
            op if years::compares(op)
                || matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor) =>
            {
                // a YEAR compares with a number as it is
                if self.is_number(rhs) && !self.is_year(lhs) {
                    read(lhs);
                } else if self.is_number(lhs) && !self.is_year(rhs) {
                    read(rhs);
                }
            }
            _ => {}
        }
    }

    fn rewrite(&self, e: &mut Expr) {
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            self.coerce_literals(n);
            self.nullif(n);
            self.truths(n);
            match n {
                Expr::Binary { lhs, op, rhs } => self.binary(lhs, *op, rhs),
                Expr::Unary {
                    op: UnOp::Neg | UnOp::Not,
                    expr,
                } => self.read_column(expr),
                // the complement of a binary string is one, of text a number
                Expr::Unary {
                    op: UnOp::BitNot,
                    expr,
                } => {
                    self.year(expr);
                    if self.kind(expr) == Some(Kind::Text) {
                        as_double(expr, Kind::Text);
                    }
                }
                Expr::Case {
                    operand: None,
                    branches,
                    ..
                } => branches.iter_mut().for_each(|(w, _)| self.read_column(w)),
                Expr::InList { expr, list, .. } if list.iter().all(|i| self.is_number(i)) => {
                    self.read_string(expr);
                }
                Expr::Cast { expr, target } => self.cast(expr, target),
                Expr::Extract { source, .. } => self.characters(source),
                Expr::FunctionCall { name, args, .. } | Expr::WindowFunction { name, args, .. } => {
                    self.call(&name.to_ascii_lowercase(), args);
                }
                Expr::ScalarSubquery(q) | Expr::Exists { subquery: q, .. } => self.select(q, false),
                Expr::InSubquery { expr, subquery, .. } => {
                    self.rewrite(expr);
                    self.select(subquery, false);
                }
                Expr::RowInSubquery { row, subquery, .. }
                | Expr::RowCmpSubquery { row, subquery, .. } => {
                    row.iter_mut().for_each(|e| self.rewrite(e));
                    self.select(subquery, false);
                }
                _ => {}
            }
            false
        });
    }

    fn call(&self, name: &str, args: &mut [Expr]) {
        self.year_arguments(name, args);
        match name {
            "sum" | "avg" | "std" | "stddev" | "stddev_pop" | "stddev_samp" | "variance"
            | "var_pop" | "var_samp" => {
                if let [arg] = args {
                    self.read_string(arg);
                }
            }
            "round" | "truncate" | "if" => {
                if let Some(arg) = args.first_mut() {
                    self.read_column(arg);
                }
            }
            "abs" | "sign" | "ceil" | "ceiling" | "floor" | "sqrt" | "exp" | "ln" | "log"
            | "log2" | "log10" | "pow" | "power" | "mod" | "sin" | "cos" | "tan" | "asin"
            | "acos" | "atan" | "atan2" | "cot" | "degrees" | "radians" => {
                args.iter_mut().for_each(|a| self.read_column(a));
            }
            _ => {}
        }
    }

    /// A written cast to a number: of a TEXT or BLOB column only the one to
    /// DOUBLE is quiet, and a binary string's characters are what is cast.
    fn cast(&self, e: &mut Expr, target: &mut CastTarget) {
        let number = match target {
            CastTarget::Float | CastTarget::Int | CastTarget::BigInt => true,
            CastTarget::Named(n) => {
                let base = n.split('(').next().unwrap_or("").trim();
                ["signed", "unsigned", "decimal", "numeric", "real"]
                    .iter()
                    .any(|t| base.eq_ignore_ascii_case(t))
            }
            _ => false,
        };
        let Some(kind) = self.kind(e).filter(|_| number) else {
            return;
        };
        match kind {
            Kind::Blob | Kind::Binary => wrap(e, CastTarget::Named(BYTES_SHOWN.into())),
            Kind::Ordinal => as_double(e, kind),
            Kind::Plain | Kind::Text => {}
        }
        if matches!(kind, Kind::Text | Kind::Blob) && *target == CastTarget::Float {
            *target = CastTarget::Named(QUIET_DOUBLE.into());
        }
    }

    /// A query with the columns of its FROM in scope, then this scope's.
    fn select(&self, s: &mut SelectStatement, bind_projected_rows: bool) {
        for c in &mut s.ctes {
            if let CteBody::Select(body) = &mut c.body {
                self.select(body, false);
            }
        }
        for (_, u) in &mut s.unions {
            self.select(u, false);
        }
        self.union_literals(s);
        self.union_truths(s);
        let ctes: Cow<'_, [Cte]> = if s.ctes.is_empty() {
            Cow::Borrowed(self.ctes)
        } else {
            Cow::Owned(s.ctes.iter().chain(self.ctes).cloned().collect())
        };
        if let Some(from) = &mut s.from {
            let outer = Scope {
                ctes: &ctes,
                ..*self
            };
            core::iter::once(&mut from.primary)
                .chain(from.joins.iter_mut().map(|j| &mut j.table))
                .filter_map(|t| t.lateral_subquery.as_deref_mut())
                .for_each(|q| outer.select(q, false));
        }
        crate::mysql_invisible::expand(s, self.cat, &ctes);
        let cols = self.columns_of(s, &ctes);
        let here = Scope {
            cols: &cols,
            own: cols.len() - self.cols.len(),
            ctes: &ctes,
            ..*self
        };
        for item in &mut s.items {
            if let SelectItem::Expr { expr, .. } = item {
                here.rewrite_select_item(expr, bind_projected_rows);
            }
        }
        let joins = s.from.iter_mut().flat_map(|f| f.joins.iter_mut());
        for e in joins
            .filter_map(|j| j.on.as_mut())
            .chain(s.where_.as_mut())
            .chain(s.having.as_mut())
        {
            here.truth(e);
        }
        let order = s.order_by.iter_mut().map(|o| &mut o.expr);
        for e in s.group_by.iter_mut().flatten().chain(order) {
            here.rewrite(e);
            hex_truths::unread(e);
        }
        if self.at.at.get() > 0 {
            hex_shared::share(s, self.cat);
        }
    }
}
