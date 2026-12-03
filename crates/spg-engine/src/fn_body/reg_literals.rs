//! A `LANGUAGE sql` body's constants of a reg* type, read when the
//! function is made: PostgreSQL 18.6 resolves the relation `nextval`,
//! `currval` and `setval` name, and a `'x'::regclass` or `'x'::regtype`,
//! as it analyses the body, and refuses a name that is not there, under
//! the literal that names it.

use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr, Literal, Statement};
use spg_sql::lexer::{self, Dialect, Token};

use crate::{Engine, EngineError};

impl Engine {
    /// The first reg* constant of `stmts` that names nothing, refused.
    pub(super) fn refuse_missing_reg_literals(
        &self,
        stmts: &[Statement],
        body: &str,
    ) -> Result<(), EngineError> {
        let mut missing: Option<(String, String)> = None;
        for stmt in stmts {
            let mut stmt = stmt.clone();
            let mut look = |e: &mut Expr| {
                crate::describe::walk_expr(e, &mut |n| {
                    if missing.is_none() {
                        missing = self.missing_reg(n);
                    }
                });
                Ok(())
            };
            let walked = match &mut stmt {
                Statement::Select(q) => crate::substitute::walk_select_exprs_mut(q, &mut look),
                Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut look),
                Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut look),
                Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut look),
                _ => Ok(()),
            };
            walked?;
            if let Some((name, message)) = missing {
                let (tokens, offsets) = lexer::tokenize_with_offsets(body, Dialect::PG)
                    .map_err(|e| EngineError::Unsupported(alloc::format!("{e:?}")))?;
                let at = tokens
                    .iter()
                    .position(|t| matches!(t, Token::String(s) if *s == name))
                    .and_then(|i| offsets.get(i).copied())
                    .unwrap_or(0);
                return Err(super::at_body(message, at));
            }
        }
        Ok(())
    }

    /// The name `e` takes as a reg* constant and the refusal of it, when it
    /// names nothing.
    fn missing_reg(&self, e: &Expr) -> Option<(String, String)> {
        let cat = self.active_catalog();
        let relation = |s: &String| {
            let (key, qualified) = crate::sequence::names::key_in_text(s);
            crate::eval::regclass_oid_for(cat, &key, qualified)
                .is_none()
                .then(|| (s.clone(), alloc::format!("relation \"{s}\" does not exist")))
        };
        match e {
            Expr::FunctionCall { name, args, .. }
                if ["nextval", "currval", "setval"]
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name)) =>
            {
                match args.first() {
                    Some(Expr::Literal(Literal::String(s))) => relation(s),
                    _ => None,
                }
            }
            Expr::Cast { expr, target } => match (&**expr, target) {
                (Expr::Literal(Literal::String(s)), CastTarget::RegClass) => relation(s),
                (Expr::Literal(Literal::String(s)), CastTarget::RegType) => {
                    let lower = s.trim().to_ascii_lowercase();
                    let known = crate::conversions::regtype_name_to_oid(&lower).is_some()
                        || crate::system_catalog::builtin_type_oid(&lower).is_some()
                        || cat.user_type_key(s.trim()).is_some();
                    (!known).then(|| (s.clone(), alloc::format!("type \"{s}\" does not exist")))
                }
                _ => None,
            },
            _ => None,
        }
    }
}
