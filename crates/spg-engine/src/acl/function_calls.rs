//! The user functions a statement calls, refused before it runs when the
//! role may not reach one's schema or may not execute it. PostgreSQL
//! refuses at that point, so the refusal comes even when no row would
//! call the function; SPG checked each call as it ran, and over no rows
//! said nothing.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement};
use spg_storage::priv_bits;

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn acl_require_calls(&self, s: &SelectStatement) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let mut denied: Option<String> = None;
        crate::statement_calls::each(s, &mut |name, args| {
            if denied.is_none() {
                denied = self.call_denied(name, args.len());
            }
        });
        denied.map_or(Ok(()), |detail| {
            Err(EngineError::Eval(crate::eval::EvalError::TypeMismatch {
                detail,
            }))
        })
    }

    /// The functions an INSERT's VALUES calls, as a SELECT of them.
    pub(crate) fn acl_require_value_calls(&self, rows: &[Vec<Expr>]) -> Result<(), EngineError> {
        let mut sub = SelectStatement::default();
        let item = |e: &Expr| spg_sql::ast::SelectItem::Expr {
            expr: e.clone(),
            alias: None,
        };
        sub.items = rows.iter().flatten().map(item).collect();
        self.acl_require_calls(&sub)
    }

    /// The refusal for a call that names exactly one user function the
    /// role may not use.
    fn call_denied(&self, name: &str, arity: usize) -> Option<String> {
        let cat = self.active_catalog();
        let all = cat.functions_on_path(&name.to_ascii_lowercase());
        if all.is_empty() {
            return self.builtin_call_denied(name, arity, None);
        }
        let candidates: Vec<_> = all
            .iter()
            .filter(|f| spg_storage::signature::identity_types(&f.args_repr).len() == arity)
            .collect();
        let [def] = candidates.as_slice() else {
            return None;
        };
        self.function_denied(def)
    }

    /// The refusal for a call of `def`'s schema. A view's body names the
    /// function itself, its schema having been used when the view was made.
    pub(crate) fn function_schema_denied(&self, def: &spg_storage::FunctionDef) -> Option<String> {
        if self.view_body_owner().is_some() {
            return None;
        }
        self.usage_denied(&def.name)
    }

    /// The refusal for a call of `def`: its schema, then itself.
    pub(crate) fn function_denied(&self, def: &spg_storage::FunctionDef) -> Option<String> {
        if self.is_superuser() {
            return None;
        }
        if let Some(refusal) = self.function_schema_denied(def) {
            return Some(refusal);
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        (super::function_privs(def, &roles) & priv_bits::EXECUTE == 0).then(|| {
            alloc::format!(
                "permission denied for function {}",
                spg_sql::namespace::bare_of(&def.name)
            )
        })
    }
}
