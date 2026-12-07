use alloc::string::String;
use core::fmt;

use super::{ColumnDef, ColumnPosition, quote_ident};

/// MySQL replaces the entire definition in MODIFY and CHANGE. CHANGE can also rename the column.
#[derive(Debug, Clone, PartialEq)]
pub struct ModifyColumn {
    /// The column as it is named now.
    pub column: String,
    /// The new name in CHANGE.
    pub rename_to: Option<String>,
    pub definition: ColumnDef,
    pub position: Option<ColumnPosition>,
    /// Explicit ALGORITHM=COPY for a single MODIFY.
    pub copy: bool,
}

impl fmt::Display for ModifyColumn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.rename_to {
            Some(name) => write!(
                f,
                "CHANGE COLUMN {} {} {}",
                quote_ident(&self.column),
                quote_ident(name),
                self.definition.ty
            ),
            None => write!(
                f,
                "MODIFY COLUMN {} {}",
                quote_ident(&self.column),
                self.definition.ty
            ),
        }?;
        if !self.definition.nullable {
            f.write_str(" NOT NULL")?;
        }
        match &self.position {
            Some(ColumnPosition::First) => f.write_str(" FIRST")?,
            Some(ColumnPosition::After(name)) => write!(f, " AFTER {}", quote_ident(name))?,
            None => {}
        }
        if self.copy {
            f.write_str(", ALGORITHM=COPY")?;
        }
        Ok(())
    }
}
