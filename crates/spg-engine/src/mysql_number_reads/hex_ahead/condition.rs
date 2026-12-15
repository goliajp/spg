use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal, SelectItem, UnOp};
use spg_storage::{Row, Value};

use crate::EngineError;
use crate::eval::{EvalContext, EvalError, as_mysql_truth, eval_expr};
use crate::mysql_number_reads::hex_marks::{local, marked};

use super::{Reader, Scope, Voice};

#[derive(Clone, Copy, PartialEq)]
enum Truth {
    False,
    True,
    Null,
}

impl Truth {
    fn literal(self) -> Literal {
        match self {
            Self::False => Literal::Bool(false),
            Self::True => Literal::Bool(true),
            Self::Null => Literal::Null,
        }
    }

    fn stops(self, op: BinOp) -> bool {
        matches!(
            (op, self),
            (BinOp::And, Self::False | Self::Null) | (BinOp::Or, Self::True)
        )
    }

    fn negate(self) -> Self {
        match self {
            Self::False => Self::True,
            Self::True => Self::False,
            Self::Null => Self::Null,
        }
    }
}

struct Chain {
    op: BinOp,
    stopped: bool,
}

#[derive(Clone, Copy)]
struct Position {
    chain: Option<usize>,
    silent: bool,
}

impl Position {
    fn silent(self, chains: &[Chain]) -> bool {
        self.chain.map_or(self.silent, |at| chains[at].stopped)
    }

    fn decide(self, value: Option<Truth>, chains: &mut [Chain]) {
        if let (Some(at), Some(value)) = (self.chain, value) {
            chains[at].stopped |= value.stops(chains[at].op);
        }
    }
}

enum Work<'a> {
    Read(&'a mut Expr, Position),
    Negate(Position),
    Combine(BinOp, Position, bool),
}

impl<'e> Reader<'e> {
    pub(super) fn condition(
        &mut self,
        expr: &mut Expr,
        scope: &Scope<'_, 'e>,
        items: &[SelectItem],
        clause: &str,
    ) -> Result<(), EngineError> {
        let root = Position {
            chain: None,
            silent: false,
        };
        let mut tasks = alloc::vec![Work::Read(expr, root)];
        let mut values: Vec<Option<Truth>> = Vec::new();
        let mut chains: Vec<Chain> = Vec::new();
        while let Some(task) = tasks.pop() {
            let (value, position) = match task {
                Work::Read(
                    Expr::Binary {
                        lhs,
                        op: op @ (BinOp::And | BinOp::Or),
                        rhs,
                    },
                    position,
                ) => {
                    let same = position.chain.filter(|&at| chains[at].op == *op);
                    let at = if let Some(existing) = same {
                        existing
                    } else {
                        let stopped = position.silent(&chains);
                        chains.push(Chain { op: *op, stopped });
                        chains.len() - 1
                    };
                    let member = Position {
                        chain: Some(at),
                        silent: false,
                    };
                    tasks.push(Work::Combine(*op, position, same.is_none()));
                    tasks.push(Work::Read(rhs, member));
                    tasks.push(Work::Read(lhs, member));
                    continue;
                }
                Work::Read(
                    Expr::Unary {
                        op: UnOp::Not,
                        expr,
                    },
                    position,
                ) => {
                    tasks.push(Work::Negate(position));
                    tasks.push(Work::Read(
                        expr,
                        Position {
                            chain: None,
                            silent: position.silent(&chains),
                        },
                    ));
                    continue;
                }
                Work::Read(expr, position) => {
                    self.expression(expr, scope, items, Some(clause))?;
                    (self.leaf(expr, position.silent(&chains))?, position)
                }
                Work::Negate(position) => (values.pop().unwrap().map(Truth::negate), position),
                Work::Combine(op, position, owns_chain) => {
                    if owns_chain {
                        chains.pop();
                    }
                    let right = values.pop().unwrap();
                    let left = values.pop().unwrap();
                    (combine(op, left, right), position)
                }
            };
            position.decide(value, &mut chains);
            values.push(value);
        }
        Ok(())
    }

    fn leaf(&mut self, expr: &mut Expr, silence: bool) -> Result<Option<Truth>, EngineError> {
        if !constant(expr) {
            return Ok(None);
        }
        let has_mark = local(expr);
        let quiet = self.voice == Voice::Quiet || silence || !has_mark;
        let result = if quiet {
            crate::mysql_div_zero::quietly(|| evaluate(expr))
        } else {
            evaluate(expr)
        };
        let answer = match result {
            Ok(answer) => answer,
            Err(e @ EvalError::StackDepthExceeded) => return Err(e.into()),
            Err(e) if !quiet => return Err(e.into()),
            Err(_) => return Ok(None),
        };
        if has_mark {
            *expr = Expr::Literal(answer.literal());
            self.changed = true;
        }
        Ok(Some(answer))
    }
}

fn combine(op: BinOp, l: Option<Truth>, r: Option<Truth>) -> Option<Truth> {
    let deciding = if op == BinOp::And {
        Truth::False
    } else {
        Truth::True
    };
    if l == Some(deciding) || r == Some(deciding) {
        return Some(deciding);
    }
    let (l, r) = (l?, r?);
    Some(if l == Truth::Null || r == Truth::Null {
        Truth::Null
    } else {
        l
    })
}

fn evaluate(expr: &Expr) -> Result<Truth, EvalError> {
    let mut ctx = EvalContext::new(&[], None);
    ctx.mysql_dialect = true;
    let value = eval_expr(expr, &Row::new(Vec::new()), &ctx)?;
    Ok(match as_mysql_truth(value)? {
        Value::Bool(false) => Truth::False,
        Value::Bool(true) => Truth::True,
        _ => Truth::Null,
    })
}

fn constant(expr: &Expr) -> bool {
    let mut pending = alloc::vec![expr];
    while let Some(expr) = pending.pop() {
        match expr {
            Expr::Literal(Literal::Integer(_) | Literal::Bool(_) | Literal::Null) => {}
            Expr::Cast {
                target: CastTarget::BigInt,
                expr,
            } if matches!(expr.as_ref(), Expr::Literal(Literal::Integer(_))) => {}
            Expr::Cast {
                target: CastTarget::Int,
                expr,
            } if crate::mysql_int_type::is_truth(expr) => pending.push(expr),
            Expr::Cast { .. } if marked(expr) => {}
            Expr::Unary {
                op: UnOp::Not | UnOp::Neg,
                expr,
            }
            | Expr::BoolTest { expr, .. } => pending.push(expr),
            Expr::Binary {
                lhs,
                op:
                    BinOp::And
                    | BinOp::Or
                    | BinOp::LogicalXor
                    | BinOp::Eq
                    | BinOp::NotEq
                    | BinOp::Lt
                    | BinOp::LtEq
                    | BinOp::Gt
                    | BinOp::GtEq
                    | BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul,
                rhs,
            } => {
                pending.push(lhs);
                pending.push(rhs);
            }
            Expr::FunctionCall { name, args, .. }
                if name.eq_ignore_ascii_case("if") && args.len() == 3 =>
            {
                pending.push(&args[0]);
                pending.extend(args[1..].iter().filter(|e| !if_branch_integer_text(e)));
            }
            Expr::FunctionCall { name, args, .. }
                if name.eq_ignore_ascii_case("ifnull") || name.eq_ignore_ascii_case("coalesce") =>
            {
                pending.extend(args);
            }
            Expr::Case {
                operand: None,
                branches,
                else_branch,
            } => {
                pending.extend(branches.iter().flat_map(|(w, t)| [w, t]));
                pending.extend(else_branch.as_deref());
            }
            _ => return false,
        }
    }
    true
}

fn if_branch_integer_text(expr: &Expr) -> bool {
    matches!(expr, Expr::Cast { target: CastTarget::Text, expr }
        if matches!(expr.as_ref(), Expr::Literal(Literal::Integer(_))))
}
