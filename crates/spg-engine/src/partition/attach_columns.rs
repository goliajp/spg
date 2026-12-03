//! Whether a table can become a partition by its columns, refused in
//! PostgreSQL 18.6's words and order: a column the parent lacks, then for
//! each of the parent's, one missing, of another type, or of another
//! collation. A partition may list them in an order of its own: what
//! reads one through its parent finds each by its name.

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
    Ok(())
}

/// Where each of the parent's columns at `positions` is in the child.
pub(crate) fn in_child(
    parent_cols: &[ColumnSchema],
    child_cols: &[ColumnSchema],
    positions: &[usize],
) -> alloc::vec::Vec<usize> {
    let at = |p: usize| {
        let name = parent_cols.get(p).map(|c| c.name.as_str());
        child_cols
            .iter()
            .position(|c| Some(c.name.as_str()) == name)
    };
    positions.iter().map(|&p| at(p).unwrap_or(p)).collect()
}

/// [`reordered`] for the partition keyed `key`.
pub(crate) fn reordered_at<'c>(
    cat: &'c spg_storage::Catalog,
    key: &str,
) -> Option<&'c [ColumnSchema]> {
    reordered(cat, super::keyed(cat, key)?)
}

/// The parent's columns of partition `c`, when it lists them in another
/// order.
pub(crate) fn reordered<'c>(
    cat: &'c spg_storage::Catalog,
    c: &spg_storage::Table,
) -> Option<&'c [ColumnSchema]> {
    use spg_storage::PartitionRole as R;
    let parent = match c.schema().partition_role.as_ref()? {
        R::Range { parent_name, .. }
        | R::List { parent_name, .. }
        | R::Hash { parent_name, .. }
        | R::Default { parent_name } => parent_name,
        _ => return None,
    };
    let pc = &super::keyed(cat, parent)?.schema().columns;
    let cc = &c.schema().columns;
    let same = pc.len() == cc.len() && pc.iter().zip(cc).all(|(p, c)| p.name == c.name);
    (!same).then_some(pc.as_slice())
}

/// RETURNING of a row in a partition listing its columns in its own
/// order: `*` names the parent's columns, in the parent's.
pub(crate) fn in_parent_order(
    items: Option<&alloc::vec::Vec<spg_sql::ast::SelectItem>>,
    parent: &[ColumnSchema],
    reordered: bool,
) -> Option<alloc::vec::Vec<spg_sql::ast::SelectItem>> {
    use spg_sql::ast::{ColumnName, Expr, SelectItem};
    let items = items?;
    if !reordered {
        return Some(items.clone());
    }
    let mut out = alloc::vec::Vec::with_capacity(items.len());
    for it in items {
        let q = match it {
            SelectItem::Wildcard => None,
            SelectItem::QualifiedWildcard(q)
                if !matches!(q.to_ascii_lowercase().as_str(), "old" | "new") =>
            {
                Some(q.clone())
            }
            other => {
                out.push(other.clone());
                continue;
            }
        };
        out.extend(parent.iter().map(|c| SelectItem::Expr {
            expr: Expr::Column(ColumnName {
                qualifier: q.clone(),
                ..ColumnName::bare(c.name.clone())
            }),
            alias: Some(c.name.clone()),
        }));
    }
    Some(out)
}
