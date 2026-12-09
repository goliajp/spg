//! The collation `pg_index.indcollation` gives each key part.

use super::super::{attr_collation, pg_attr_collation_named};
use super::CatalogIndex;
use spg_storage::{Catalog, DataType};

/// `pg_index.indcollation` for key part `i` of type `ty`: the collation the
/// key names, else its column's, else its type's; 0 for a type that has none.
pub(in crate::system_catalog) fn part_collation_oid(
    cat: &Catalog,
    ci: &CatalogIndex,
    i: usize,
    ty: Option<spg_storage::DataType>,
) -> u32 {
    let Some(ty) = ty.filter(|t| {
        matches!(
            t,
            DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Name
        )
    }) else {
        return 0;
    };
    let named = ci.part_collations.get(i).and_then(Option::as_deref);
    let column = || {
        let expression = ci.part_expressions.get(i).is_some_and(Option::is_some);
        let col = cat
            .get(&ci.table)?
            .schema()
            .columns
            .get(*ci.columns.get(i)?)?;
        (!expression).then(|| attr_collation(cat, col))
    };
    let oid = match named {
        Some(n) if let Some(made) = crate::collate_identity::made_oid(n) => i64::from(made),
        Some(n) => pg_attr_collation_named(ty, Some(n)),
        None => column().unwrap_or(100),
    };
    u32::try_from(oid).unwrap_or(0)
}
