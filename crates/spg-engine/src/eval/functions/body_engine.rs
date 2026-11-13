//! The engine a SQL function's query body runs through. An index key is
//! computed with the table borrowed for writing and no engine at hand, so
//! there the body reads a copy of the catalog instead.

use core::cell::OnceCell;

use spg_storage::FunctionDef;

use crate::Engine;
use crate::eval::{EvalContext, EvalError};
use crate::trigger_reads::TriggerReader;

/// The context's engine, else one over its catalog, made once per call.
pub(super) struct BodyEngine<'c> {
    ctx: &'c EvalContext<'c>,
    scratch: OnceCell<TriggerReader>,
}

impl<'c> BodyEngine<'c> {
    pub(super) fn new(ctx: &'c EvalContext<'c>) -> Self {
        BodyEngine {
            ctx,
            scratch: OnceCell::new(),
        }
    }

    pub(super) fn get(&self, def: &FunctionDef) -> Result<&Engine, EvalError> {
        if let Some(engine) = self.ctx.engine {
            return Ok(engine);
        }
        let cat = self.ctx.catalog.ok_or_else(|| EvalError::TypeMismatch {
            detail: alloc::format!(
                "function {:?}: a body that runs a query needs the catalog",
                def.name
            ),
        })?;
        Ok(self
            .scratch
            .get_or_init(|| TriggerReader::over(cat))
            .engine())
    }
}
