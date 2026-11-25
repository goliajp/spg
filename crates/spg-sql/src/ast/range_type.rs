//! `CREATE TYPE name AS RANGE (subtype = …, …)`: the options as written.
//! A name an option gives may be schema-qualified, so it is kept as its parts.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{ColumnTypeName, quote_ident};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeTypeOptions {
    /// `None` when not written, which the engine refuses
    pub subtype: Option<ColumnTypeName>,
    /// the subtype's name as written when it is not a built-in type
    pub subtype_user: Option<String>,
    pub subtype_opclass: Option<Vec<String>>,
    pub collation: Option<Vec<String>>,
    pub canonical: Option<Vec<String>>,
    pub subtype_diff: Option<Vec<String>>,
    pub multirange_type_name: Option<Vec<String>>,
    /// the first key no range type takes, which the engine refuses
    pub unrecognized: Option<String>,
}

impl fmt::Display for RangeTypeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut items: Vec<String> = Vec::new();
        match (&self.subtype_user, &self.subtype) {
            (Some(u), _) => items.push(alloc::format!("subtype = {}", quote_ident(u))),
            (None, Some(t)) => items.push(alloc::format!("subtype = {t}")),
            (None, None) => {}
        }
        let named = [
            ("subtype_opclass", &self.subtype_opclass),
            ("collation", &self.collation),
            ("canonical", &self.canonical),
            ("subtype_diff", &self.subtype_diff),
            ("multirange_type_name", &self.multirange_type_name),
        ];
        for (key, parts) in named {
            if let Some(parts) = parts {
                let quoted: Vec<String> = parts.iter().map(|p| quote_ident(p)).collect();
                items.push(alloc::format!("{key} = {}", quoted.join(".")));
            }
        }
        write!(f, "RANGE ({})", items.join(", "))
    }
}
