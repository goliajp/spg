//! `TABLESAMPLE BERNOULLI(p) | SYSTEM(p) [REPEATABLE(seed)]` after a
//! relation, lowered to a per-row draw conjoined to the statement's WHERE.

use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec::Vec;

use super::{ParseError, Parser};
use crate::ast::{BinOp, CallSyntax, Expr, FromClause, Literal, SampleMethod};
use crate::lexer::Token;

impl Parser {
    /// The sample clause, when one follows; kept out of the relation's own
    /// frame, which nested queries recurse through.
    #[inline(never)]
    pub(super) fn parse_tablesample(&mut self) -> Result<(), ParseError> {
        if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("tablesample")) {
            self.advance();
            let method = self.expect_ident_like()?;
            let method = if method.eq_ignore_ascii_case("bernoulli") {
                SampleMethod::Bernoulli
            } else if method.eq_ignore_ascii_case("system") {
                SampleMethod::System
            } else {
                return Err(self.err(alloc::format!(
                    "TABLESAMPLE method {method:?} not supported; use BERNOULLI or SYSTEM"
                )));
            };
            if !matches!(self.peek(), Token::LParen) {
                return Err(self.err(alloc::format!(
                    "expected '(' after TABLESAMPLE {}, got {:?}",
                    method.to_string().to_ascii_uppercase(),
                    self.peek()
                )));
            }
            self.advance();
            let percent = self.parse_expr(0)?;
            if !matches!(self.peek(), Token::RParen) {
                return Err(self.err(alloc::format!(
                    "expected ')' after TABLESAMPLE percentage, got {:?}",
                    self.peek()
                )));
            }
            self.advance();
            // REPEATABLE(seed) → a deterministic per-row draw seeded by
            // `seed`, so the sample is stable across repeats and rescans.
            // Non-REPEATABLE keeps the non-deterministic `random()` draw.
            let mut sample_seed: Option<Expr> = None;
            if matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case("repeatable")) {
                self.advance();
                if !matches!(self.peek(), Token::LParen) {
                    return Err(self.err(alloc::format!(
                        "expected '(' after REPEATABLE, got {:?}",
                        self.peek()
                    )));
                }
                self.advance();
                let seed = self.parse_expr(0)?;
                if !matches!(self.peek(), Token::RParen) {
                    return Err(self.err(alloc::format!(
                        "expected ')' after REPEATABLE seed, got {:?}",
                        self.peek()
                    )));
                }
                self.advance();
                sample_seed = Some(seed);
            }
            let draw = match sample_seed {
                Some(seed) => Expr::FunctionCall {
                    syntax: CallSyntax::Written,
                    name: "__tsm_fract".to_string(),
                    args: alloc::vec![seed],
                },
                None => Expr::FunctionCall {
                    syntax: CallSyntax::Written,
                    name: "random".to_string(),
                    args: Vec::new(),
                },
            };
            self.pending_sample_preds.push((
                method,
                Expr::Binary {
                    lhs: Box::new(draw),
                    op: BinOp::Lt,
                    rhs: Box::new(Expr::Binary {
                        lhs: Box::new(percent),
                        op: BinOp::Div,
                        rhs: Box::new(Expr::Literal(Literal::Float(100.0))),
                    }),
                },
            ));
        }
        Ok(())
    }
}

pub(super) fn sampled_where(
    from: Option<&mut FromClause>,
    where_: Option<Expr>,
    sample_preds: Vec<(SampleMethod, Expr)>,
) -> Option<Expr> {
    // The existing lowering filters the entire SELECT. It can stand for
    // written sampling only where that SELECT scans a single relation.
    if let (Some(from), [(method, _)]) = (from, sample_preds.as_slice())
        && from.joins.is_empty()
        && !from.primary.only
        && (from.primary.lateral_subquery.is_none() || from.primary.renamed_relation)
    {
        from.primary.sample_method = Some(*method);
    }
    sample_preds.into_iter().fold(where_, |acc, (_, pred)| {
        Some(match acc {
            Some(w) => Expr::Binary {
                lhs: Box::new(pred),
                op: BinOp::And,
                rhs: Box::new(w),
            },
            None => pred,
        })
    })
}
