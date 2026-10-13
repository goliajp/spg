//! What a `LANGUAGE sql` function's last statement answers, against the
//! type the function is declared to return. PostgreSQL 18.6 refuses at
//! CREATE FUNCTION a final statement that answers no row, one that answers
//! more than one column for a scalar type, and a column no assignment cast
//! takes to that type, a literal of no type counting as text.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CastTarget, CreateFunctionStatement, Expr, FunctionArgMode, FunctionReturn, SelectItem,
    Statement,
};
use spg_storage::{ColumnSchema, DataType};

use crate::system_catalog::pg_type_oid;
use crate::{Engine, EngineError};

/// A result type: a built-in one, or a user type by its key.
#[derive(PartialEq)]
enum Ty {
    Builtin(DataType),
    User(String),
}

impl Engine {
    /// Refuses the final statement of `s`'s body, `last` being the columns
    /// it answers when it answers rows, and whether its one column's type
    /// is plain from how it is written.
    pub(super) fn sql_result_fits(
        &self,
        s: &CreateFunctionStatement,
        answers: bool,
        last: Option<(Vec<ColumnSchema>, bool)>,
    ) -> Result<(), EngineError> {
        let Some(want) = self.declared_result(s) else {
            return Ok(());
        };
        let mismatch = |detail: &str| EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("42P13"),
            message: alloc::format!(
                "return type mismatch in function declared to return {}\nDETAIL:  {detail}\n\
                 CONTEXT:  SQL function \"{}\"",
                self.result_name(&want),
                spg_sql::namespace::bare_of(&s.name)
            ),
        };
        if !answers {
            return Err(mismatch(
                "Function's final statement must be SELECT or INSERT/UPDATE/DELETE/MERGE RETURNING.",
            ));
        }
        let Some((cols, plain)) = last else {
            return Ok(());
        };
        let [col] = cols.as_slice() else {
            return Err(mismatch("Final statement must return exactly one column."));
        };
        let got = [
            &col.user_enum_type,
            &col.user_domain_type,
            &col.user_composite_type,
        ]
        .into_iter()
        .flatten()
        .next()
        .map_or(Ty::Builtin(col.ty), |k| Ty::User(k.clone()));
        // text is also what describing answers for a type it cannot tell
        if self.result_takes(&want, &got) || (got == Ty::Builtin(DataType::Text) && !plain) {
            return Ok(());
        }
        let actual = alloc::format!("Actual return type is {}.", self.result_name(&got));
        Err(mismatch(&actual))
    }

    /// The scalar type `s` returns, when its body's answer is judged
    /// against one: not a row type, a record, a table or OUT parameters.
    fn declared_result(&self, s: &CreateFunctionStatement) -> Option<Ty> {
        let outs = s
            .args
            .iter()
            .any(|a| matches!(a.mode, FunctionArgMode::Out | FunctionArgMode::InOut));
        if outs {
            return None;
        }
        let raw = match &s.returns {
            FunctionReturn::Type(t) => {
                return Some(Ty::Builtin(crate::conversions::column_type_to_data_type(
                    *t,
                )));
            }
            FunctionReturn::Other(raw) => raw.trim(),
            _ => return None,
        };
        let raw = match raw.get(..6) {
            Some(head) if head.eq_ignore_ascii_case("setof ") => raw[6..].trim(),
            _ => raw,
        };
        let cat = self.active_catalog();
        if let Some(key) = cat.user_type_key(raw) {
            let scalar =
                cat.enum_types().contains_key(&key) || cat.domain_types().contains_key(&key);
            return scalar.then_some(Ty::User(key));
        }
        if raw.eq_ignore_ascii_case("record") || cat.get(raw).is_some() {
            return None;
        }
        crate::conversions::type_name_to_data_type(raw).map(Ty::Builtin)
    }

    /// Whether an assignment cast takes `got` to `want`.
    fn result_takes(&self, want: &Ty, got: &Ty) -> bool {
        if want == got {
            return true;
        }
        // a domain is its base type to anything else
        if let Ty::User(g) = got
            && let Some(base) = self.domain_base(g)
        {
            return self.result_takes(want, &base);
        }
        if let Ty::User(k) = want
            && let Some(base) = self.domain_base(k)
        {
            return self.result_takes(&base, got);
        }
        match (want, got) {
            (Ty::Builtin(t), Ty::Builtin(f)) => crate::casts::assignable(*f, *t),
            // an enum is written to a string type through its text
            (Ty::Builtin(t), Ty::User(_)) => matches!(pg_type_oid(*t), 19 | 25 | 1042 | 1043),
            _ => false,
        }
    }

    /// What the domain `key` is over, when it is a domain.
    fn domain_base(&self, key: &str) -> Option<Ty> {
        let d = self.active_catalog().domain_types().get(key)?;
        Some(match &d.base_domain {
            Some(parent) => Ty::User(parent.clone()),
            None => Ty::Builtin(d.base_type),
        })
    }

    /// Whether `stmt` is a SELECT of one column whose type its spelling
    /// gives: a literal, a cast to a built-in type, or a column of a table
    /// it reads.
    pub(super) fn plainly_typed(&self, stmt: &Statement) -> bool {
        let Statement::Select(q) = stmt else {
            return false;
        };
        let ([SelectItem::Expr { expr, .. }], true) = (q.items.as_slice(), q.unions.is_empty())
        else {
            return false;
        };
        let cat = self.active_catalog();
        let tables_only = q.ctes.is_empty()
            && q.from.iter().all(|f| {
                core::iter::once(&f.primary)
                    .chain(f.joins.iter().map(|j| &j.table))
                    .all(|t| {
                        t.unnest_expr.is_none()
                            && t.generate_series_args.is_none()
                            && t.lateral_subquery.is_none()
                            && t.jsonb_each_text_arg.is_none()
                            && cat.get(&t.name).is_some()
                    })
            });
        match expr {
            Expr::Literal(_) => true,
            Expr::Cast { target, .. } => !matches!(target, CastTarget::Named(_)),
            Expr::Column(_) => tables_only,
            _ => false,
        }
    }

    fn result_name(&self, ty: &Ty) -> String {
        match ty {
            Ty::Builtin(t) => {
                crate::conversions::regtype_oid_to_name_owned(pg_type_oid(*t)).unwrap_or_default()
            }
            Ty::User(k) => alloc::format!("{}", spg_sql::namespace::display_key(k)),
        }
    }
}
