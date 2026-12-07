use spg_storage::{ColumnSchema, DataType};

use crate::Engine;

pub(super) enum VarcharGrowth {
    SamePrefix,
    WiderPrefix,
}

impl VarcharGrowth {
    pub(super) fn between(old: &ColumnSchema, new: &ColumnSchema, copy: bool) -> Option<Self> {
        let (DataType::Varchar(before), DataType::Varchar(after)) = (old.ty, new.ty) else {
            return None;
        };
        let mut same_type = new.clone();
        same_type.ty = old.ty;
        if copy && new.runtime_default.is_none() && old.runtime_default.is_none() {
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
        Some(if before <= short_limit && after > short_limit {
            Self::WiderPrefix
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
