use spg_storage::{ColumnSchema, DataType};

pub(super) fn widens_varchar_in_place(old: &ColumnSchema, new: &ColumnSchema) -> bool {
    let (DataType::Varchar(before), DataType::Varchar(after)) = (old.ty, new.ty) else {
        return false;
    };
    let collation = crate::system_catalog::mysql_collation_name(old);
    let bytes = crate::mysql_decl::char_bytes(crate::mysql_decl::charset_of(collation));
    // crossing 255 bytes changes the size of MySQL's length prefix
    let short_limit = 255 / bytes;
    before > 0
        && before < after
        && (before <= short_limit) == (after <= short_limit)
        && &ColumnSchema {
            ty: old.ty,
            ..new.clone()
        } == old
}
