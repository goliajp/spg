/// How a [`super::Expr::FunctionCall`] was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallSyntax {
    /// `lower(a)` — reports the function's name.
    Written,
    /// `a ~ b` — reports `?column?`, as every operator does.
    Operator,
    /// `a !~ b`: the call under the NOT the parser wraps it in, kept apart
    /// from a written `NOT (a ~ b)`.
    NegatedOperator,
    /// `pg_catalog.lower(a)` — the built-in, whatever the search path holds.
    Catalog,
    /// `a AT TIME ZONE z` — a built-in written in SQL's own syntax, and shown back in it.
    Sql,
    /// The aggregate in the parser's lowered `ARRAY(SELECT …)` constructor.
    ArraySubquery,
    /// A scalar array aggregate written in fresh read-only SQL.
    WrittenArrayAggregate,
    /// MySQL compound interval operands whose syntax matters to diagnostics.
    MysqlCompoundInterval {
        base_cast: Option<crate::mysql_interval::ExplicitBaseCast>,
        quantity_parameter: bool,
    },
}

impl CallSyntax {
    /// Whether the source names the function without a special SQL syntax.
    #[must_use]
    pub fn is_written(self) -> bool {
        matches!(self, Self::Written | Self::WrittenArrayAggregate)
    }
}
