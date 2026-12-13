use spg_storage::{ColumnSchema, DataType, Value};

use crate::Engine;

pub(super) enum VarcharGrowth {
    SamePrefix,
    SamePrefixWithChangedDefault,
    WiderPrefix,
}

impl VarcharGrowth {
    pub(super) fn between(old: &ColumnSchema, new: &ColumnSchema, copy: bool) -> Option<Self> {
        let (DataType::Varchar(before), DataType::Varchar(after)) = (old.ty, new.ty) else {
            return None;
        };
        let changed_literal_default = !copy
            && old.default != new.default
            && [old, new].into_iter().all(|col| {
                matches!(&col.default, Some(Value::Text(_)))
                    && col.runtime_default.is_none()
                    && !col.mysql.as_ref().is_some_and(|meta| meta.expr_default)
            });
        let mut same_type = new.clone();
        same_type.ty = old.ty;
        if copy || changed_literal_default {
            same_type.default.clone_from(&old.default);
            same_type.default_text.clone_from(&old.default_text);
        }
        if before == 0 || before >= after || same_type != *old {
            return None;
        }
        let collation = crate::system_catalog::mysql_collation_name(old);
        let bytes = crate::mysql_decl::char_bytes(crate::mysql_decl::charset_of(collation));
        // MySQL sizes the length prefix from the declared maximum in bytes.
        let short_limit = 255 / bytes;
        if before <= short_limit && after > short_limit {
            return (!changed_literal_default).then_some(Self::WiderPrefix);
        }
        Some(if changed_literal_default {
            Self::SamePrefixWithChangedDefault
        } else {
            Self::SamePrefix
        })
    }
}

impl Engine {
    pub(super) fn widen_varchar_metadata(&mut self, key: &str, pos: usize, new: ColumnSchema) {
        let table = self
            .active_catalog_mut()
            .get_by_key_mut(key)
            .expect("column's table still exists");
        table.schema_mut().columns[pos] = new;
        self.mysql_note_alter_records(0);
    }
}
