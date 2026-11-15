//! An `XMLTABLE(…)` FROM item, and the text it is stored as, which reads
//! back to the same item.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{CastTarget, Expr, SrcToken, quote_ident};

/// `XMLTABLE([XMLNAMESPACES(…),] row PASSING doc COLUMNS …)`.
#[derive(Debug, Clone, PartialEq)]
pub struct XmlTable {
    /// `uri AS prefix`, or `DEFAULT uri` with no prefix
    pub namespaces: Vec<(Option<String>, Expr)>,
    /// the row XPath; each node it selects is one row
    pub row: Expr,
    /// the document the row XPath runs over
    pub doc: Expr,
    /// where the document starts, for a refusal of its type
    pub doc_at: SrcToken,
    pub columns: Vec<XmlTableColumn>,
}

/// One entry of XMLTABLE's COLUMNS list.
#[derive(Debug, Clone, PartialEq)]
pub struct XmlTableColumn {
    pub name: String,
    /// `None` for `FOR ORDINALITY`
    pub ty: Option<CastTarget>,
    /// the written PATH; without one the column's name is the path
    pub path: Option<Expr>,
    pub default: Option<Expr>,
    /// where the default starts, for a refusal of its value
    pub default_at: SrcToken,
    /// the default reads a column of the items to its left, so it is
    /// evaluated each time it is needed and never ahead of that
    pub default_reads_columns: bool,
    pub not_null: bool,
}

impl XmlTable {
    /// Every expression the item carries, in the order the statement
    /// writes them.
    pub fn exprs(&self) -> impl Iterator<Item = &Expr> {
        (self.namespaces.iter().map(|(_, e)| e))
            .chain([&self.row, &self.doc])
            .chain(
                self.columns
                    .iter()
                    .flat_map(|c| c.path.iter().chain(&c.default)),
            )
    }

    /// The mutable twin of [`Self::exprs`].
    pub fn exprs_mut(&mut self) -> impl Iterator<Item = &mut Expr> {
        let Self {
            namespaces,
            row,
            doc,
            doc_at: _,
            columns,
        } = self;
        (namespaces.iter_mut().map(|(_, e)| e))
            .chain([row, doc])
            .chain((columns.iter_mut()).flat_map(|c| c.path.iter_mut().chain(c.default.iter_mut())))
    }
}

impl fmt::Display for XmlTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("XMLTABLE(")?;
        if !self.namespaces.is_empty() {
            let items: Vec<String> = (self.namespaces.iter())
                .map(|(p, e)| match p {
                    Some(p) => alloc::format!("({e}) AS {}", quote_ident(p)),
                    None => alloc::format!("DEFAULT ({e})"),
                })
                .collect();
            write!(f, "XMLNAMESPACES({}), ", items.join(", "))?;
        }
        write!(f, "({}) PASSING ({}) COLUMNS ", self.row, self.doc)?;
        for (i, c) in self.columns.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            f.write_str(&quote_ident(&c.name))?;
            let Some(ty) = &c.ty else {
                f.write_str(" FOR ORDINALITY")?;
                continue;
            };
            write!(f, " {ty}")?;
            if let Some(p) = &c.path {
                write!(f, " PATH ({p})")?;
            }
            if let Some(d) = &c.default {
                write!(f, " DEFAULT ({d})")?;
            }
            if c.not_null {
                f.write_str(" NOT NULL")?;
            }
        }
        f.write_str(")")
    }
}
