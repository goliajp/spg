//! The written sample clause and the filter it lowered into.

use core::fmt;

use super::{BinOp, Expr, Literal, SelectStatement};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleMethod {
    Bernoulli,
    System,
}

impl fmt::Display for SampleMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bernoulli => "bernoulli",
            Self::System => "system",
        })
    }
}

/// The arguments of a written TABLESAMPLE, borrowed from the lowered predicate.
#[derive(Debug)]
pub struct TableSample<'a> {
    method: SampleMethod,
    percent: &'a Expr,
    seed: Option<&'a Expr>,
}

impl fmt::Display for TableSample<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TABLESAMPLE {} ({})", self.method, self.percent)?;
        if let Some(seed) = self.seed {
            write!(f, " REPEATABLE ({seed})")?;
        }
        Ok(())
    }
}

impl SelectStatement {
    /// Split the parser's sample conjunct from the written WHERE for SQL rendering.
    pub fn written_filters(&self) -> (Option<TableSample<'_>>, Option<&Expr>) {
        let where_ = self.where_.as_ref();
        let method = self
            .from
            .as_ref()
            .filter(|from| from.joins.is_empty())
            .and_then(|from| from.primary.sample_method);
        if let (Some(method), Some(predicate)) = (method, where_) {
            let (sample, filter) = match predicate {
                Expr::Binary {
                    lhs,
                    op: BinOp::And,
                    rhs,
                } => (lhs.as_ref(), Some(rhs.as_ref())),
                sample => (sample, None),
            };
            if let Some(sample) = sample_clause(method, sample) {
                return (Some(sample), filter);
            }
        }
        (None, where_)
    }
}

fn sample_clause(method: SampleMethod, predicate: &Expr) -> Option<TableSample<'_>> {
    let Expr::Binary {
        lhs: draw,
        op: BinOp::Lt,
        rhs: fraction,
    } = predicate
    else {
        return None;
    };
    let Expr::FunctionCall { name, args, .. } = draw.as_ref() else {
        return None;
    };
    let seed = match (name.as_str(), args.as_slice()) {
        ("__tsm_fract", [seed]) => Some(seed),
        ("random", []) => None,
        _ => return None,
    };
    let Expr::Binary {
        lhs: percent,
        op: BinOp::Div,
        rhs: scale,
    } = fraction.as_ref()
    else {
        return None;
    };
    if !matches!(scale.as_ref(), Expr::Literal(Literal::Float(100.0))) {
        return None;
    }
    Some(TableSample {
        method,
        percent,
        seed,
    })
}
