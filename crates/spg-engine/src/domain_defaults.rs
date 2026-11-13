//! A domain's default as the columns of the domain take it, as PostgreSQL
//! 18.6 does: a call (`nextval`, `now()`) is made at each insert, a constant
//! is the column's; and when `ALTER DOMAIN … SET / DROP DEFAULT` changes it,
//! the columns with no default of their own take the new one.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType};

use crate::{Engine, EngineError};

/// `col`, of a domain over `base_type` whose default is `src`, taking it.
pub(crate) fn take(
    col: &mut ColumnSchema,
    src: &str,
    base_type: DataType,
    cat: &Catalog,
) -> Result<(), EngineError> {
    let expr = spg_sql::parser::parse_expression(src).map_err(|e| {
        EngineError::Storage(spg_storage::StorageError::Corrupt(alloc::format!(
            "domain default {src:?} failed to re-parse: {e:?}"
        )))
    })?;
    if crate::ddl::is_runtime_default_expr(&expr) {
        col.runtime_default = Some(src.to_string());
        return Ok(());
    }
    let empty: Vec<ColumnSchema> = Vec::new();
    let ctx = crate::eval::EvalContext::new(&empty, None).with_catalog(cat);
    let row = spg_storage::Row { values: Vec::new() };
    let v = crate::eval::eval_expr(&expr, &row, &ctx).map_err(EngineError::Eval)?;
    // a row type's default takes that type's field names
    let comp = (col.user_composite_type.as_ref()).and_then(|c| cat.composite_types().get(c));
    let v = match comp {
        Some(def) => crate::eval::apply_composite_cast_pub(v.into_owned(), def, Some(cat))
            .map_err(EngineError::Eval)?,
        None => v,
    };
    col.default = Some(crate::conversions::coerce_value(
        v, base_type, &col.name, 0,
    )?);
    Ok(())
}

impl Engine {
    /// The domain `name`'s default changed: each column of it with no
    /// default of its own (none written, so none shown in `pg_attrdef`)
    /// takes the new one, or none.
    pub(crate) fn domain_default_changed(&mut self, name: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(dom) = cat.domain_types().get(name).cloned() else {
            return Ok(());
        };
        let mut edits: Vec<(String, usize, ColumnSchema)> = Vec::new();
        for key in cat.table_names() {
            let Some(t) = cat.get_by_key(&key) else {
                continue;
            };
            for (i, c) in t.schema().columns.iter().enumerate() {
                if c.user_domain_type.as_deref() != Some(name) || c.default_text.is_some() {
                    continue;
                }
                let mut c = c.clone();
                (c.default, c.runtime_default) = (None, None);
                if let Some(src) = &dom.default {
                    take(&mut c, src, dom.base_type, cat)?;
                }
                edits.push((key.clone(), i, c));
            }
        }
        let cat = self.active_catalog_mut();
        for (key, i, c) in edits {
            if let Some(t) = cat.get_mut(&key) {
                let col = &mut t.schema_mut().columns[i];
                (col.default, col.runtime_default) = (c.default, c.runtime_default);
            }
        }
        Ok(())
    }
}
