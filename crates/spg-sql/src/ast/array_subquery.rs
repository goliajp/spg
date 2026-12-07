use core::fmt;

use super::{CallSyntax, Expr, SelectItem, SelectStatement};

impl SelectStatement {
    /// The source query of a parsed `ARRAY(SELECT …)` constructor. A
    /// hand-written scalar query can have the same shape as the lowering.
    #[must_use]
    pub fn written_array_query(&self) -> Option<&SelectStatement> {
        let [
            SelectItem::Expr {
                expr:
                    Expr::FunctionCall {
                        syntax: CallSyntax::ArraySubquery,
                        ..
                    },
                ..
            },
        ] = self.items.as_slice()
        else {
            return None;
        };
        self.from.as_ref()?.primary.lateral_subquery.as_deref()
    }
}

pub(super) fn fmt_scalar_subquery(s: &SelectStatement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match s.written_array_query() {
        Some(query) => write!(f, "ARRAY({query})"),
        None => write!(f, "({s})"),
    }
}
