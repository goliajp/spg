//! The warning a PostgreSQL timestamp column declared with more than six
//! fractional digits raises. PostgreSQL 18.6, measured: the column keeps
//! precision 6, and the type is read twice while the statement runs. The
//! first reading binds each column's type in order, warns with the type
//! name's position, and stops at the first type it cannot find; the second
//! builds the row description, after duplicate column names are refused and
//! before defaults, constraints or the relation's existence are checked, and
//! warns again without a position.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnDef, PrecisionWarning};

use crate::{Engine, EngineError};

/// The warnings a statement's column list raises.
pub(crate) struct DeclaredPrecision {
    warnings: Vec<PrecisionWarning>,
    /// Every column's type was found, so the second reading happens.
    complete: bool,
}

impl Engine {
    /// The first reading of `columns`: the warnings of the columns before the first whose type
    /// or collation is not found. None when no column warns.
    pub(crate) fn declared_precision(&self, columns: &[ColumnDef]) -> Option<DeclaredPrecision> {
        if columns.iter().all(|c| c.precision_warning.is_none()) {
            return None;
        }
        let mut warnings = Vec::new();
        for c in columns {
            if !self.declared_type_found(c) {
                return Some(DeclaredPrecision {
                    warnings,
                    complete: false,
                });
            }
            warnings.extend(c.precision_warning.clone());
        }
        Some(DeclaredPrecision {
            warnings,
            complete: true,
        })
    }

    /// Queue the first reading's warnings, each at its type name.
    pub(crate) fn warn_bound_precision(&mut self, d: Option<&DeclaredPrecision>) {
        for w in d.iter().flat_map(|d| &d.warnings) {
            let mut message = w.message.clone();
            if let Some(at) = w.position {
                crate::error_fields::write_named(&mut message, b'P', &alloc::format!("{at}"));
            }
            self.warning(message);
        }
    }

    /// Queue the second reading's warnings, when the first found every type.
    pub(crate) fn warn_described_precision(&mut self, d: Option<&DeclaredPrecision>) {
        for w in d.iter().filter(|d| d.complete).flat_map(|d| &d.warnings) {
            self.warning(w.message.clone());
        }
    }

    /// Whether binding `c`'s type and collation finds them: a type that is no type
    /// (a pseudo-type) or that the role may not use is refused later, as PostgreSQL does.
    fn declared_type_found(&self, c: &ColumnDef) -> bool {
        if c.user_type_ref.is_none() && c.collation_name.is_none() {
            return true;
        }
        let probe = ColumnDef {
            default: None,
            check: None,
            generated_stored_expr: None,
            ..c.clone()
        };
        let cat = self.active_catalog();
        let mut col = match crate::ddl::column_def_to_schema_in(probe, false, Some(cat)) {
            Ok(col) => col,
            Err(e) => return !not_found(&e),
        };
        if let Err(e) = self.resolve_declared_type(&mut col) {
            return !not_found(&e);
        }
        let Some(written) = col.collation_name.clone() else {
            return true;
        };
        let name: String = self.bound_collation(&written).0;
        col.collation_name = Some(name.clone());
        crate::collate_column::refuse_on_column(&col, cat).is_ok()
            && crate::collate::is_known(&name)
    }
}

/// An error binding a name raises when what it names is not there, or cannot take a collation.
fn not_found(e: &EngineError) -> bool {
    matches!(
        crate::sqlstate::error_to_wire(e).0.as_ref(),
        "42704" | "3F000" | "42804"
    )
}
