//! The primary key a WHERE pins, as the keys the table's map of cold rows
//! files rows under. A column is taken only where the key an index seek
//! would probe with is the key the map made from the stored value; any
//! other column leaves the statement to read every cold row through its
//! WHERE, which compares as the WHERE does.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{ColumnSchema, DataType, IndexKey, Table, Value};

use crate::index_access::{collated_column, probe_key, resolve_col_literal_pair};

/// One key per column of the primary key `pk`, in its order, when every
/// one is pinned by an equality among the conjuncts of `w`, and each is a
/// column [`takes`] with the value it is compared to.
pub(super) fn pk_keys(
    w: &Expr,
    table: &Table,
    alias: &str,
    mysql: bool,
    pk: &[usize],
) -> Option<Vec<IndexKey>> {
    let mut keys: Vec<Option<IndexKey>> = alloc::vec![None; pk.len()];
    let mut conjuncts = alloc::vec![w];
    while let Some(e) = conjuncts.pop() {
        match e {
            Expr::Binary {
                lhs,
                op: BinOp::And,
                rhs,
            } => conjuncts.extend([&**lhs, &**rhs]),
            Expr::Binary {
                lhs,
                op: BinOp::Eq,
                rhs,
            } => {
                let Some((col, value, key)) = pinned_value_and_key(lhs, rhs, table, alias, mysql)
                else {
                    continue;
                };
                let Some(at) = pk.iter().position(|&c| c == col) else {
                    continue;
                };
                if keys[at].is_none() {
                    let columns = &table.schema().columns;
                    if !takes(&columns[col], &value, mysql, table.db_collation()) {
                        return None;
                    }
                    keys[at] = Some(key?);
                }
            }
            _ => {}
        }
    }
    keys.into_iter().collect()
}

/// The column `lhs = rhs` compares to a constant, the value the constant
/// is for the column, and the key an index seek probes the column's index
/// with: `None` for that last where the seek declines.
fn pinned_value_and_key(
    lhs: &Expr,
    rhs: &Expr,
    table: &Table,
    alias: &str,
    mysql: bool,
) -> Option<(usize, Value<'static>, Option<IndexKey>)> {
    let columns = &table.schema().columns;
    let (col, value) = resolve_col_literal_pair(lhs, rhs, columns, alias)
        .or_else(|| resolve_col_literal_pair(rhs, lhs, columns, alias))?;
    let key = probe_key(columns, col, &value, mysql, table.db_collation());
    Some((col, value, key))
}

/// Whether column `col`, compared to `value`, is one whose probe key is
/// the key [`IndexKey::from_value`] made of the stored value. A locale
/// collation probes with a sort key, and a MySQL PAD SPACE collation
/// finds `'abc'` for `'abc '`, which a lookup by bytes does not.
fn takes(col: &ColumnSchema, value: &Value<'_>, mysql: bool, db_coll: &str) -> bool {
    use Value as V;
    match col.ty {
        DataType::SmallInt | DataType::Int | DataType::BigInt => {
            matches!(value, V::SmallInt(_) | V::Int(_) | V::BigInt(_))
        }
        DataType::Numeric { .. } => matches!(
            value,
            V::SmallInt(_) | V::Int(_) | V::BigInt(_) | V::Numeric { .. } | V::NumericBig(_)
        ),
        DataType::Uuid => matches!(value, V::Uuid(_)),
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) => {
            matches!(value, V::Text(_) | V::BpChar(_))
                && collated_column(col, db_coll).is_none()
                && !(mysql && crate::collate::pads_space(col.collation_name.as_deref()))
        }
        _ => false,
    }
}
