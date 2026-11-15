//! Arithmetic over item sequences and the `.keyvalue()` object ids.

use alloc::rc::Rc;
use alloc::vec::Vec;

use super::ast::{Node, Op};
use super::exec::{Cx, Fail, Found, R, Res};
use super::item::J;
use super::{err, num};
use crate::eval::EvalError;

impl Cx<'_> {
    /// evaluate, then (in lax mode) spread arrays among the results
    pub(crate) fn exec_unwrap_result(
        &mut self,
        n: &Node,
        jb: &J,
        unwrap: bool,
    ) -> Result<Vec<J>, Fail> {
        let mut seq = Vec::new();
        self.exec(n, jb, Some(&mut seq))?;
        if !(unwrap && self.lax) {
            return Ok(seq);
        }
        let mut out = Vec::with_capacity(seq.len());
        for v in seq {
            match v {
                J::Arr(a) => out.extend(a.iter().cloned()),
                other => out.push(other),
            }
        }
        Ok(out)
    }

    pub(crate) fn binary_arith(
        &mut self,
        n: &Node,
        op: Op,
        l: &Node,
        r: &Node,
        jb: &J,
        found: Found<'_>,
    ) -> R {
        let lseq = self.exec_unwrap_result(l, jb, true)?;
        let rseq = self.exec_unwrap_result(r, jb, true)?;
        let single = |seq: &[J]| match seq {
            [J::Num(v)] => Some(v.clone()),
            _ => None,
        };
        let Some(a) = single(&lseq) else {
            return self.fail(operand_error("left", op));
        };
        let Some(b) = single(&rseq) else {
            return self.fail(operand_error("right", op));
        };
        let Some(v) = num::arith(op, &a, &b) else {
            return self.fail(err("22012", "division by zero"));
        };
        if n.next.is_none() && found.is_none() {
            return Ok(Res::Ok);
        }
        self.next(n, J::num(v), found)
    }

    pub(crate) fn unary_arith(
        &mut self,
        n: &Node,
        minus: bool,
        a: &Node,
        jb: &J,
        mut found: Found<'_>,
    ) -> R {
        let seq = self.exec_unwrap_result(a, jb, true)?;
        let mut res = Res::NotFound;
        let has_next = n.next.is_some();
        for v in seq {
            let J::Num(num) = v else {
                if found.is_none() && !has_next {
                    continue;
                }
                let sign = if minus { "-" } else { "+" };
                return self.fail(err(
                    "2203B",
                    alloc::format!(
                        "operand of unary jsonpath operator {sign} is not a numeric value"
                    ),
                ));
            };
            if found.is_none() && !has_next {
                return Ok(Res::Ok);
            }
            let v = if minus {
                J::num(num.neg())
            } else {
                J::Num(num)
            };
            if self.next(n, v, found.as_deref_mut())? == Res::Ok {
                if found.is_none() {
                    return Ok(Res::Ok);
                }
                res = Res::Ok;
            }
        }
        Ok(res)
    }

    /// the offset-derived id PG reports for an object in `.keyvalue()`
    pub(crate) fn object_id(&mut self, obj: &J) -> i64 {
        let (base_id, base) = self.base;
        let offset = match (base, obj.container_id()) {
            (Some(base), Some(me)) => {
                let doc = if Some(base) == self.root.container_id() {
                    Some(self.root.clone())
                } else if Some(base) == self.vars.as_ref().and_then(J::container_id) {
                    self.vars.clone()
                } else {
                    self.generated
                        .iter()
                        .find(|g| g.container_id() == Some(base))
                        .cloned()
                };
                let map = match (self.offsets.get(&base), doc) {
                    (Some(m), _) => Some(m.clone()),
                    (None, Some(doc)) => {
                        let m = Rc::new(super::item::container_offsets(&doc));
                        self.offsets.insert(base, m.clone());
                        Some(m)
                    }
                    (None, None) => None,
                };
                map.and_then(|m| m.get(&me).copied()).unwrap_or(0)
            }
            _ => 0,
        };
        offset as i64 + base_id as i64 * 10_000_000_000
    }
}

fn operand_error(side: &str, op: Op) -> EvalError {
    err(
        "22038",
        alloc::format!(
            "{side} operand of jsonpath operator {} is not a single numeric value",
            op.name()
        ),
    )
}
