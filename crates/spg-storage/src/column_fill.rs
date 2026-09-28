//! Writing one column of every row, as a table rewrite does.

use super::*;

impl Table {
    /// Give column `pos` of each row the value at the same place in
    /// `values`. For a column no index covers yet: one just added.
    pub fn set_column_values(&mut self, pos: usize, values: Vec<Value<'static>>) {
        let mut rows: PersistentVec<Row<'static>> = PersistentVec::new();
        for (row, v) in self.rows.iter().zip(values) {
            let mut cells = row.values.clone();
            cells[pos] = v;
            rows.push_mut(Row::new(cells));
        }
        self.invalidate_expr_indices();
        self.rows = rows;
    }
}
