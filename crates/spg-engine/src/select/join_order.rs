//! Sort keys for the joined row and its computed projection.
use alloc::vec::Vec;

use spg_sql::ast::{Expr, OrderBy, SelectStatement};
use spg_storage::Row;

use super::{ProjectedItem, srf_order_output_cols};
use crate::EngineError;
use crate::collate::Collated;
use crate::eval::EvalContext;
use crate::orderby::{self, OrderKey, mysql_distinct::JoinAliases};

pub(super) struct JoinOrderKeys<'a> {
    order: &'a [OrderBy],
    projected: Vec<Option<usize>>,
    aliases: Option<JoinAliases>,
}

impl<'a> JoinOrderKeys<'a> {
    pub(super) fn new(
        stmt: &SelectStatement,
        order: &'a [OrderBy],
        projection: &[ProjectedItem],
        ctx: &EvalContext<'_>,
    ) -> Self {
        let projected = srf_order_output_cols(order, projection)
            .into_iter()
            .map(|col| {
                col.filter(|&index| !matches!(projection[index].expr, Expr::Column(_)))
                    .map(|index| ctx.columns.len() + index)
            })
            .collect();
        Self {
            order,
            projected,
            aliases: JoinAliases::bind(stmt, order, projection, ctx),
        }
    }

    pub(super) fn order(&self) -> &[OrderBy] {
        self.aliases
            .as_ref()
            .map_or(self.order, |aliases| &aliases.order)
    }

    pub(super) fn key_collations(
        &self,
        distinct: bool,
        context: &EvalContext<'_>,
        source: &mut Vec<Option<Collated>>,
    ) -> Result<Option<Vec<Option<Collated>>>, EngineError> {
        (context.mysql_dialect && (distinct || self.aliases.is_some()))
            .then(|| self.sort_collations(context, core::mem::take(source)))
            .transpose()
    }

    pub(super) fn source_collations(
        &self,
        stmt: &SelectStatement,
        ctx: &EvalContext<'_>,
    ) -> Vec<Option<Collated>> {
        let include_concat = !stmt.distinct && self.aliases.is_none();
        orderby::mysql_join::source_collations(stmt, self.order, ctx, include_concat)
    }

    pub(super) fn sort_collations(
        &self,
        ctx: &EvalContext<'_>,
        source: Vec<Option<Collated>>,
    ) -> Result<Vec<Option<Collated>>, EngineError> {
        let mut collations = orderby::order_by_collations(self.order(), ctx)?;
        for (base, inherited) in collations.iter_mut().zip(source) {
            if inherited.is_some() {
                *base = inherited;
            }
        }
        Ok(collations)
    }

    pub(super) fn alias_context<'ctx>(
        &'ctx self,
        base: &EvalContext<'ctx>,
    ) -> Option<EvalContext<'ctx>> {
        self.aliases.as_ref().map(|aliases| aliases.context(base))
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
        let row = if self.aliases.is_some() || self.projected.iter().any(Option::is_some) {
            let mut values = input.values.clone();
            values.extend(output.values.iter().cloned());
            combined = Row::new(values);
            &combined
        } else {
            input
        };
        orderby::build_order_keys_bound(
            self.order(),
            &self.projected,
            collations,
            row,
            context,
            &mut keys,
        )?;
        Ok(keys)
    }
}
