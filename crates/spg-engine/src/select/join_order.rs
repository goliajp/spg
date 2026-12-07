//! Sort keys for the joined row and its computed projection.
use alloc::vec::Vec;

use spg_sql::ast::{Expr, OrderBy};
use spg_storage::Row;

use super::{ProjectedItem, srf_order_output_cols};
use crate::EngineError;
use crate::collate::Collated;
use crate::eval::EvalContext;
use crate::orderby::{self, OrderKey};

pub(super) struct JoinOrderKeys<'a> {
    order: &'a [OrderBy],
    projected: Vec<Option<usize>>,
}

impl<'a> JoinOrderKeys<'a> {
    pub(super) fn new(order: &'a [OrderBy], projection: &[ProjectedItem], base: usize) -> Self {
        let projected = srf_order_output_cols(order, projection)
            .into_iter()
            .map(|col| {
                col.filter(|&index| !matches!(projection[index].expr, Expr::Column(_)))
                    .map(|index| base + index)
            })
            .collect();
        Self { order, projected }
    }

    pub(super) fn build(
        &self,
        input: Option<&Row<'static>>,
        output: &Row<'static>,
        collations: &[Option<Collated>],
        context: &EvalContext<'_>,
    ) -> Result<Vec<OrderKey>, EngineError> {
        let mut keys = Vec::new();
        if self.order.is_empty() {
            return Ok(keys);
        }
        let input = input.expect("materialised for order by");
        // Read the projected value so a volatile expression runs only once
        let combined;
        let row = if self.projected.iter().any(Option::is_some) {
            let mut values = input.values.clone();
            values.extend(output.values.iter().cloned());
            combined = Row::new(values);
            &combined
        } else {
            input
        };
        orderby::build_order_keys_bound(
            self.order,
            &self.projected,
            collations,
            row,
            context,
            &mut keys,
        )?;
        Ok(keys)
    }
}
