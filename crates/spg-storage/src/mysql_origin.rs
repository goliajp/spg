//! Where a MySQL result column is read from, which MySQL's column
//! definition names.

use alloc::string::String;

/// The schema, table (as the statement names it) and source table and
/// column a projected column reads, with the source column's key flags
/// (MySQL's PRI_KEY, UNIQUE_KEY, MULTIPLE_KEY, UNSIGNED, AUTO_INCREMENT,
/// NO_DEFAULT_VALUE, PART_KEY bits) and MySQL integer width, which its
/// widened storage type does not give. Runtime only, never persisted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MysqlOrigin {
    pub db: String,
    pub table: String,
    pub org_table: String,
    pub org_name: String,
    pub flags: u16,
    pub int_width: Option<crate::MysqlIntWidth>,
    /// A DECIMAL column's precision and scale.
    pub decimal: Option<(u16, u16)>,
}
