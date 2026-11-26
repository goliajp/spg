//! An `EXCLUDE` table constraint as SQL.

use core::fmt;

use super::{TableConstraint, quote_ident};

/// `c`, an `EXCLUDE` constraint, as SQL.
pub(super) fn fmt(c: &TableConstraint, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let TableConstraint::Exclude {
        name,
        method,
        elements,
        deferrable,
        initially_deferred,
    } = c
    else {
        return Ok(());
    };
    if let Some(n) = name {
        write!(f, "CONSTRAINT {} ", quote_ident(n))?;
    }
    f.write_str("EXCLUDE ")?;
    if let Some(m) = method {
        write!(f, "USING {m} ")?;
    }
    f.write_str("(")?;
    for (i, (col, op)) in elements.iter().enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        write!(f, "{} WITH {op}", quote_ident(col))?;
    }
    f.write_str(")")?;
    if *deferrable {
        f.write_str(" DEFERRABLE")?;
    }
    if *initially_deferred {
        f.write_str(" INITIALLY DEFERRED")?;
    }
    Ok(())
}
