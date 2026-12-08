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
    /// The first reading of `columns`: the warnings of the columns up to the first whose type
    /// or collation is not found, a type with a precision being found before its collation is
    /// looked up. None when no column warns.
    pub(crate) fn declared_precision(&self, columns: &[ColumnDef]) -> Option<DeclaredPrecision> {
        if columns.iter().all(|c| c.precision_warning.is_none()) {
            return None;
        }
        let mut warnings = Vec::new();
        for (c, nth) in columns.iter().zip(collate_counts(columns)) {
            warnings.extend(c.precision_warning.clone());
            if self.declared_type_error(c, nth).is_some() {
                return Some(DeclaredPrecision {
                    warnings,
                    complete: false,
                });
            }
        }
        Some(DeclaredPrecision {
            warnings,
            complete: true,
        })
    }

    /// Queue the first reading's warnings, each at its type name.
    pub(crate) fn warn_bound_precision(&mut self, d: Option<&DeclaredPrecision>) {
        for w in d.iter().flat_map(|d| &d.warnings) {
            self.warning_at(w.message.clone(), w.position);
        }
    }

    /// Queue the second reading's warnings, when the first found every type.
    pub(crate) fn warn_described_precision(&mut self, d: Option<&DeclaredPrecision>) {
        for w in d.iter().filter(|d| d.complete).flat_map(|d| &d.warnings) {
            self.warning(w.message.clone());
        }
    }

    /// The error binding the first column whose type or collation is not found, which
    /// PostgreSQL 18.6 raises before any column's default is read.
    pub(crate) fn refuse_unbound_type(&self, columns: &[ColumnDef]) -> Result<(), EngineError> {
        let mut errors = (columns.iter().zip(collate_counts(columns)))
            .map(|(c, nth)| self.declared_type_error(c, nth));
        match errors.find_map(core::convert::identity) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// The error binding `c`'s type or collation raises when what it names is not found: a
    /// type that is no type (a pseudo-type) or that the role may not use is refused later, as
    /// PostgreSQL does. A collation error points at `c`'s COLLATE, the `nth` of the statement.
    fn declared_type_error(&self, c: &ColumnDef, nth: usize) -> Option<EngineError> {
        if c.user_type_ref.is_none() && c.collation_name.is_none() {
            return None;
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
            Err(e) => return not_found(&e).then_some(e),
        };
        if let Err(e) = self.resolve_declared_type(&mut col) {
            return not_found(&e).then_some(e);
        }
        let written = col.collation_name.clone()?;
        let name: String = self.bound_collation(&written).0;
        // the collation is looked up before whether the type takes one is asked
        if !crate::collate::is_known(&name) || self.unlisted_declared(&written) {
            return Some(self.undeclarable_collation(&written, &name, nth));
        }
        col.collation_name = Some(name);
        let at = spg_sql::element_position::Element::Word {
            from: 0,
            word: "collate".into(),
            nth,
        };
        (crate::collate_column::refuse_on_column(&col, cat).err()).map(|e| EngineError::Located {
            at,
            inner: alloc::boxed::Box::new(e),
        })
    }
}

impl Engine {
    /// The warnings of an `ALTER COLUMN … TYPE` with a precision above 6, sent as PostgreSQL
    /// 18.6 sends them: it binds each retyped column's type in turn, warning at the type name,
    /// and stops at the first column or type it cannot find; when it found them all, it warns
    /// again, unplaced, for each as it describes the new row. A missing table warns nothing.
    pub(crate) fn bind_retype_warnings(&mut self, s: &spg_sql::ast::AlterTableStatement) {
        let mut parsed = core::mem::take(&mut self.sess_mut().retype_warnings);
        if parsed.is_empty() || !self.notice_severity_reaches_client(crate::NoticeSeverity::Warning)
        {
            return;
        }
        let cat = self.active_catalog();
        let Some(table) = cat.get(&s.name) else {
            return;
        };
        let columns = &table.schema().columns;
        let mut bound = alloc::vec::Vec::new();
        let mut all_found = true;
        for t in &s.targets {
            let spg_sql::ast::AlterTableTarget::AlterColumnType {
                column, user_type, ..
            } = t
            else {
                continue;
            };
            let known = user_type
                .as_ref()
                .is_none_or(|u| cat.user_type_key(u).is_some());
            if !known || !columns.iter().any(|c| &c.name == column) {
                all_found = false;
                break;
            }
            if let Some(i) = parsed.iter().position(|(_, c, _)| c == column) {
                bound.push(parsed.remove(i));
            }
        }
        for (at, _, message) in &bound {
            self.warning_at(message.clone(), Some(*at));
        }
        if all_found {
            for (_, _, message) in bound {
                self.warning_at(message, None);
            }
        }
    }
}

/// For each column, how many columns before it declare a COLLATE.
fn collate_counts(columns: &[ColumnDef]) -> impl Iterator<Item = usize> + '_ {
    columns.iter().scan(0, |seen, c| {
        let nth = *seen;
        *seen += usize::from(c.collation_name.is_some());
        Some(nth)
    })
}

/// An error binding a name raises when what it names is not there, or cannot take a collation.
fn not_found(e: &EngineError) -> bool {
    matches!(
        crate::sqlstate::error_to_wire(e).0.as_ref(),
        "42704" | "3F000" | "42804"
    )
}
