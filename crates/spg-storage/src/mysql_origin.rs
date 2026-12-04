//! Where a MySQL result column is read from, which MySQL's column
//! definition names.

use alloc::string::String;
use alloc::vec::Vec;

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
    pub members: Option<MysqlMembers>,
    /// What a ZEROFILL source column pads its values to.
    pub zerofill: Option<MysqlZerofill>,
}

/// A ZEROFILL column's display: the digits its text is padded to with
/// leading zeros, and a `FLOAT(m,d)`'s `d`, the places it prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MysqlZerofill {
    pub width: u8,
    pub places: Option<u8>,
}

impl MysqlZerofill {
    /// `text` padded to the width; a longer one stays whole.
    #[must_use]
    pub fn pad(self, text: &str) -> String {
        alloc::format!("{text:0>width$}", width = usize::from(self.width))
    }
}

/// The members an ENUM or SET column declares, whose places are its numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MysqlMembers {
    Enum(Vec<String>),
    Set(Vec<String>),
}

impl crate::ColumnSchema {
    #[must_use]
    pub fn mysql_members(&self) -> Option<MysqlMembers> {
        let set = || self.inline_set_variants.clone().map(MysqlMembers::Set);
        let one = self.inline_enum_variants.clone().map(MysqlMembers::Enum);
        one.or_else(set)
    }

    /// Whether MySQL declared it BOOLEAN or TINYINT(1), and so shows the 1.
    #[must_use]
    pub fn is_mysql_boolean(&self) -> bool {
        self.mysql_int_width == Some(crate::MysqlIntWidth::Tiny)
            && self.mysql_len == Some(1)
            && !self.is_unsigned
    }
}
