//! What a MySQL CREATE TABLE says of a column or a table beside its types,
//! and SHOW CREATE TABLE says back.

use alloc::string::String;
use core::fmt;

/// The type a TEXT or BLOB column was declared with, which caps its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MysqlLobSize {
    Tiny,
    Plain,
    Medium,
    Long,
}

impl MysqlLobSize {
    /// The smallest that holds `bytes`.
    #[must_use]
    pub const fn holding(bytes: u64) -> Self {
        match bytes {
            0..=0xff => Self::Tiny,
            0x100..=0xffff => Self::Plain,
            0x1_0000..=0xff_ffff => Self::Medium,
            _ => Self::Long,
        }
    }

    #[must_use]
    pub const fn limit(self) -> u64 {
        match self {
            Self::Tiny => 0xff,
            Self::Plain => 0xffff,
            Self::Medium => 0xff_ffff,
            Self::Long => 0xffff_ffff,
        }
    }

    /// What its type's name starts with: `tiny`, as in `tinytext`.
    #[must_use]
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Plain => "",
            Self::Medium => "medium",
            Self::Long => "long",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MysqlColumn {
    pub size: Option<MysqlLobSize>,
    /// The `n` of `TEXT(n)` or `BLOB(n)`, whose character set says the size.
    pub lob_len: Option<u32>,
    /// The character set as written; the collation says it once stored.
    pub charset: Option<String>,
    /// `VARCHAR(9) BINARY`: the character set's `_bin` collation.
    pub bin: bool,
    /// `DEFAULT (expr)`, which is shown as written, a constant too.
    pub expr_default: bool,
    /// `ALTER COLUMN … DROP DEFAULT`: an INSERT must give the column a value,
    /// a nullable one too.
    pub no_default: bool,
    /// `VARCHAR(0)`, `CHAR(0)`, `VARBINARY(0)`: PostgreSQL's `varchar`, which
    /// is held the same way, has no length.
    pub empty: bool,
    /// `NULL` was written; not kept.
    pub says_null: bool,
    /// Whether the column said its character set or its collation.
    pub own_charset: bool,
    pub comment: Option<String>,
    pub invisible: bool,
    /// The digits a ZEROFILL column is shown with.
    pub zerofill: Option<u8>,
    /// A generated column that is not STORED.
    pub is_virtual: bool,
    /// `UNSIGNED` was written; not kept.
    pub says_unsigned: bool,
    /// A width was written after the type, `int(11)`; not kept.
    pub says_width: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MysqlTableOptions {
    pub charset: Option<String>,
    pub collation: Option<String>,
    pub comment: Option<String>,
}

impl fmt::Display for MysqlTableOptions {
    /// The options, a space before each.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(c) = &self.charset {
            write!(f, " CHARACTER SET = {c}")?;
        }
        if let Some(c) = &self.collation {
            write!(f, " COLLATE = {c}")?;
        }
        if let Some(c) = &self.comment {
            write!(f, " COMMENT = '{}'", c.replace('\'', "''"))?;
        }
        Ok(())
    }
}
