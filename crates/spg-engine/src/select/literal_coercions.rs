//! The string literals a SELECT compares with, or computes against, a type
//! known without reading a row, and the string constants it casts.

use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use crate::{Engine, EngineError};

impl Engine {
    /// A string literal that cannot be read as the type it is compared with,
    /// or a string constant as the type it is cast to, refused before the
    /// scan: PostgreSQL reads both when it analyses the statement, so
    /// `r = 'abc'` on a `real` column fails on an empty table too. A literal
    /// of another kind, or an operand whose type needs a row, is left to the
    /// row-time path. Then the same of each query inside it.
    ///
    /// # Errors
    /// The input function's, in PostgreSQL 18.6's words.
    pub(crate) fn validate_literal_coercions(
        &self,
        stmt: &SelectStatement,
    ) -> Result<(), EngineError> {
        // analysed before its values were substituted in
        if crate::unread::outer_checked::active() {
            return Ok(());
        }
        let cols = crate::describe::columns::named(self.active_catalog(), stmt);
        self.check_literals(stmt, &cols)?;
        self.refuse_nested_selects(stmt)
    }

    /// [`Self::validate_literal_coercions`] where the statement reads `cols`.
    pub(crate) fn check_literals(
        &self,
        stmt: &SelectStatement,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        let (mut pairs, mut casts) = (Vec::new(), Vec::new());
        let items = stmt.items.iter().filter_map(|it| match it {
            spg_sql::ast::SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let clauses = stmt.where_.iter().chain(&stmt.having);
        // a log an older release wrote replays what it committed reading no GROUP BY key
        // and no cast constant here
        let replay = crate::replay_mode::older_release();
        let keys = stmt.group_by.iter().flatten().filter(|_| !replay);
        for e in items
            .chain(clauses)
            .chain(keys)
            .chain(&stmt.distinct_on)
            .chain(stmt.order_by.iter().map(|o| &o.expr))
        {
            let (p, c) = (pairs.len(), casts.len());
            collect_literal_coercions(e, cols, &mut pairs, &mut casts);
            // the walk ends with the leftmost, which PostgreSQL reads first
            pairs[p..].reverse();
            casts[c..].reverse();
        }
        // a cast constant is evaluated as a row would evaluate it; the notices
        // and MySQL warnings it raises are the run's to raise
        let ctx = self.ev_ctx(&[], None);
        let mut before = core::mem::take(&mut *self.eval_notices.lock());
        let row = spg_storage::Row::new(Vec::new());
        for c in casts.iter().filter(|_| !replay) {
            let read = crate::mysql_div_zero::quietly(|| crate::eval::eval_expr(c, &row, &ctx));
            if let Err(e) = read
                && !domain_input(self.active_catalog(), c)
            {
                let mut raised = self.eval_notices.lock();
                before.append(&mut raised);
                *raised = before;
                return Err(e.into());
            }
        }
        *self.eval_notices.lock() = before;
        // MySQL reads such a literal by its leading number, with a warning
        if cols.is_empty() || self.sess().speaks_mysql {
            return Ok(());
        }
        for (ty, lit, after) in pairs {
            // a relative word is read when the statement runs
            if crate::eval::relative_dates::relative_word_target(&lit, ty).is_some()
                || crate::reg_columns::reg_cast_target(&ty).is_some()
            {
                continue;
            }
            if let Err(EngineError::Eval(ev)) =
                crate::conversions::coerce_value(spg_storage::Value::text(lit.clone()), ty, "", 0)
            {
                let e = EngineError::Eval(ev);
                return Err(match after {
                    Some(from) => crate::operand_types::literal_after(from, &lit, e),
                    None => e,
                });
            }
        }
        Ok(())
    }
}

/// Whether `cast` reads a string a domain's base type takes: the domain's
/// own constraints are the run's to check.
fn domain_input(cat: &Catalog, cast: &Expr) -> bool {
    let Expr::Cast { expr, target } = cast else {
        return false;
    };
    let (Expr::Literal(Literal::String(text)), CastTarget::Named(name)) = (&**expr, target) else {
        return false;
    };
    let Some(d) = cat.domain_types().get(name) else {
        return false;
    };
    cat.domain_enum_base(name).is_none()
        && cat.domain_composite_base(name).is_none()
        && crate::conversions::coerce_value(
            spg_storage::Value::text(text.clone()),
            d.base_type,
            "",
            0,
        )
        .is_ok()
}

/// Every `(type, string literal, its column's token)` triple a statement asks PostgreSQL to
/// coerce, an unknown literal meeting an operand whose type is known without
/// a row, into `out`, and every string constant it casts into `casts`. See
/// [`Engine::validate_literal_coercions`].
fn collect_literal_coercions(
    e: &Expr,
    cols: &[ColumnSchema],
    out: &mut Vec<(spg_storage::DataType, alloc::string::String, Option<usize>)>,
    casts: &mut Vec<Expr>,
) {
    use spg_sql::ast::BinOp;
    // The type an operand has without reading a row. A column or a cast
    // only: a call's result type is knowable too, but PostgreSQL then
    // resolves the OVERLOAD rather than the literal, which is a
    // different question.
    let certain = |x: &Expr| -> Option<spg_storage::DataType> {
        match x {
            Expr::Column(_) | Expr::Cast { .. } => crate::describe::describe_expr_type(x, cols),
            _ => None,
        }
    };
    // A string literal meeting a text-family type needs no coercion —
    // it IS one — and a json column takes any text the parser accepts,
    // which is the row-time path's question.
    let text_like = |t: spg_storage::DataType| {
        matches!(
            t,
            spg_storage::DataType::Text
                | spg_storage::DataType::Varchar(_)
                | spg_storage::DataType::Char(_)
                | spg_storage::DataType::Name
                | spg_storage::DataType::Json
                | spg_storage::DataType::Jsonb
        )
    };
    // The one walk, so a nested operand is reached the same way the top
    // one is. `for_each_node_mut` hands over every node including this.
    let mut walked = e.clone();
    let Ok(()) = walked.for_each_node_mut::<core::convert::Infallible>(
        &mut |node| {
            // a cast string is a constant, evaluated before any row is read
            if let Expr::Cast { expr, .. } = node
                && let Expr::Literal(Literal::String(_)) = &**expr
            {
                casts.push(node.clone());
            }
            if let Expr::Binary { lhs, op, rhs } = node
                && matches!(
                    op,
                    BinOp::Eq
                        | BinOp::NotEq
                        | BinOp::Lt
                        | BinOp::LtEq
                        | BinOp::Gt
                        | BinOp::GtEq
                        | BinOp::Add
                        | BinOp::Sub
                        | BinOp::Mul
                        | BinOp::Div
                )
            {
                for (a, b, left) in [(&**lhs, &**rhs, false), (&**rhs, &**lhs, true)] {
                    let (Some(ty), Expr::Literal(Literal::String(s))) = (certain(a), b) else {
                        continue;
                    };
                    let oid = crate::system_catalog::pg_type_oid(ty);
                    // the literal is read as the operator it reaches takes it:
                    // `tz + '1 hour'` an interval; a built-in type's operator it
                    // reaches none of is refused by the operand types, and a
                    // type of an extension's reads it as its own
                    let read =
                        crate::default_text::untyped_operand(&alloc::format!("{op}"), oid, left)
                            .and_then(crate::conversions::regtype_oid_to_name)
                            .and_then(crate::conversions::type_name_to_data_type)
                            .or_else(|| {
                                (crate::system_catalog::builtin_types::category(oid).is_none())
                                    .then(|| crate::eval::binop::vectors::any_dimension(ty))
                            });
                    // a literal right after its column is found from that column's token
                    let after = match a {
                        Expr::Column(c) if !left => c.token.index(),
                        _ => None,
                    };
                    if let Some(ty) = read.filter(|_| !text_like(ty)) {
                        out.push((ty, s.clone(), after));
                    }
                }
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}
