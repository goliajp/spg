//! The collations a PL/pgSQL body's variables declare, resolved when the
//! function is made and before a DO block runs, as PostgreSQL 18.6 compiles
//! a body: a name no collation answers to is 42704, MySQL's and SPG's
//! spellings included, and then a type that takes none is 42804.

use alloc::vec::Vec;

use spg_sql::ast::{FunctionArgType, PlPgSqlBlock, PlPgSqlStmt, PlPgSqlStmtKind as K, SrcToken};

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn resolve_declared_collations(
        &self,
        block: &PlPgSqlBlock,
    ) -> Result<(), EngineError> {
        // a body a log replays is made as the release that logged it made it
        if self.sess().speaks_mysql || crate::replay_mode::active() {
            return Ok(());
        }
        for d in &block.declarations {
            let Some(c) = d.collation.as_deref() else {
                continue;
            };
            self.resolve_clause_collation(c, SrcToken::NONE)?;
            let ty = match &d.ty {
                FunctionArgType::Typed(t) => alloc::format!("{t}"),
                FunctionArgType::Raw(r) => r.clone(),
            };
            if let Some(t) = crate::conversions::type_name_to_data_type(&ty)
                && !crate::collate::is_collatable(&t)
            {
                let shown = crate::conversions::pg_type_name_for_error(t);
                return Err(EngineError::Raised {
                    sqlstate: "42804".into(),
                    message: alloc::format!("collations are not supported by type {shown}"),
                });
            }
        }
        let mut inner = Vec::new();
        nested(&block.statements, &mut inner);
        for h in &block.exception_handlers {
            nested(&h.body, &mut inner);
        }
        inner
            .into_iter()
            .try_for_each(|b| self.resolve_declared_collations(b))
    }
}

/// The blocks `stmts` hold, at any depth short of another block.
fn nested<'a>(stmts: &'a [PlPgSqlStmt], out: &mut Vec<&'a PlPgSqlBlock>) {
    for st in stmts {
        match &st.kind {
            K::Block(b) => out.push(b),
            K::If {
                branches,
                else_branch,
            } => {
                branches.iter().for_each(|(_, b)| nested(b, out));
                nested(else_branch, out);
            }
            K::Case {
                branches,
                else_branch,
                ..
            } => {
                branches.iter().for_each(|(_, b)| nested(b, out));
                nested(else_branch.as_deref().unwrap_or_default(), out);
            }
            K::ForQuery { body, .. }
            | K::ForExecute { body, .. }
            | K::While { body, .. }
            | K::Loop { body, .. }
            | K::ForEach { body, .. }
            | K::ForRange { body, .. }
            | K::ForCursor { body, .. } => nested(body, out),
            _ => {}
        }
    }
}
