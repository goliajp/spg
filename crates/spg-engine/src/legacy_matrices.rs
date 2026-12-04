//! A column an older release declared `int[][]`, `bigint[][]`, `text[][]`
//! or `bool[][]` was stored with a two-dimensional type of its own, which
//! takes no matrix of another form and compares with nothing; PostgreSQL
//! has one array type for every number of dimensions. After recovery such
//! a column becomes the plain array column, and its values that type's
//! shaped arrays.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, DataType};

/// The plain array type of an older two-dimensional one.
fn plain(ty: DataType) -> Option<DataType> {
    Some(match ty {
        DataType::IntArray2D => DataType::IntArray,
        DataType::BigIntArray2D => DataType::BigIntArray,
        DataType::TextArray2D => DataType::TextArray,
        DataType::BoolArray2D => DataType::BoolArray,
        _ => return None,
    })
}

/// Retype every such column of `cat` and rewrite its values; `true` when
/// there was one, so the host writes the catalog out again.
pub(crate) fn convert(cat: &mut Catalog) -> bool {
    let keys: Vec<String> = cat
        .iter_tables()
        .filter(|t| t.schema().columns.iter().any(|c| plain(c.ty).is_some()))
        .map(|t| t.schema().name.clone())
        .collect();
    for key in &keys {
        let Some(table) = cat.get_mut(key) else {
            continue;
        };
        let positions: Vec<usize> = (table.schema().columns.iter().enumerate())
            .filter_map(|(i, c)| plain(c.ty).is_some().then_some(i))
            .collect();
        for &p in &positions {
            let sc = &mut table.schema_mut().columns[p];
            sc.ty = plain(sc.ty).expect("filtered above");
            // declared with two `[]`s, which `attndims` still reports
            sc.array_ndims = Some(2);
        }
        for i in 0..table.rows().len() {
            let mut values = table.rows()[i].values.clone();
            let mut changed = false;
            for &p in &positions {
                if let Some(v) = values[p].matrix_as_shaped() {
                    values[p] = v;
                    changed = true;
                }
            }
            if changed {
                table
                    .update_row(i, values)
                    .expect("the same values, retyped, fit the table they came from");
            }
        }
    }
    !keys.is_empty()
}
