//! Whether a table can become a partition by its columns, refused in
//! PostgreSQL 18.6's words and order: a column the parent lacks, then for
//! each of the parent's, one missing, of another type, or of another
//! collation.

use alloc::format;
use alloc::string::String;

use spg_storage::ColumnSchema;

use super::raised;
use crate::EngineError;

fn named<'c>(cols: &'c [ColumnSchema], name: &str) -> Option<&'c ColumnSchema> {
    cols.iter().find(|c| c.name == name)
}

fn type_of(c: &ColumnSchema) -> (&spg_storage::DataType, Option<&str>, Option<&str>) {
    (
        &c.ty,
        c.user_enum_type.as_deref(),
        c.user_domain_type.as_deref(),
    )
}

fn collation_of(c: &ColumnSchema) -> Option<String> {
    let name = c.collation_name.as_deref()?.to_ascii_lowercase();
    (name != "default").then_some(name)
}

pub(crate) fn check(
    child: &str,
    parent: &str,
    child_cols: &[ColumnSchema],
    parent_cols: &[ColumnSchema],
) -> Result<(), EngineError> {
    let (child, parent) = (
        spg_sql::namespace::relname(child),
        spg_sql::namespace::relname(parent),
    );
    if let Some(c) = child_cols
        .iter()
        .find(|c| named(parent_cols, &c.name).is_none())
    {
        let msg = format!(
            "table \"{child}\" contains column \"{}\" not found in parent \"{parent}\" \
             DETAIL: The new partition may contain only the columns present in parent.",
            c.name
        );
        return Err(raised("42804", msg));
    }
    for p in parent_cols {
        let Some(c) = named(child_cols, &p.name) else {
            let msg = format!("child table is missing column \"{}\"", p.name);
            return Err(raised("42804", msg));
        };
        if type_of(c) != type_of(p) {
            let msg = format!(
                "child table \"{child}\" has different type for column \"{}\"",
                p.name
            );
            return Err(raised("42804", msg));
        }
        if collation_of(c) != collation_of(p) {
            let msg = format!(
                "child table \"{child}\" has different collation for column \"{}\"",
                p.name
            );
            return Err(raised("42P21", msg));
        }
    }
    let ordered = child_cols
        .iter()
        .zip(parent_cols)
        .all(|(c, p)| c.name == p.name);
    if !ordered {
        let msg = format!(
            "a partition whose columns are in another order than its parent's is not supported: \
             \"{child}\" and \"{parent}\""
        );
        return Err(raised("0A000", msg));
    }
    Ok(())
}
