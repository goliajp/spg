//! Predicates: three-valued comparisons, `&&` / `||` / `!`, `exists`,
//! `is unknown`, `starts with` and `like_regex`.

use alloc::string::String;
use alloc::vec::Vec;

use super::ast::{Item, Node, Op, RE_DOTALL, RE_ICASE, RE_MLINE, RE_QUOTE};
use super::exec::{Cx, Fail, Found, R, Res};
use super::item::J;
use super::{JpError, err};
use crate::eval::CompiledRe;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tri {
    True,
    False,
    Unknown,
}

impl Tri {
    fn of(b: bool) -> Self {
        if b { Self::True } else { Self::False }
    }
}

/// compile a like_regex pattern with its XQuery flags; `q` quotes the
/// whole pattern, and without `s` a dot does not match a newline
pub(crate) fn compile_regex(pattern: &str, flags: u8) -> Result<CompiledRe, JpError> {
    let pat: String = if flags & RE_QUOTE != 0 {
        let mut q = String::with_capacity(pattern.len() * 2);
        for c in pattern.chars() {
            if !c.is_alphanumeric() && c != ' ' {
                q.push('\\');
            }
            q.push(c);
        }
        q
    } else {
        String::from(pattern)
    };
    let newline_dot = flags & (RE_DOTALL | RE_QUOTE) != 0;
    let line_anchors = flags & RE_MLINE != 0 && flags & RE_QUOTE == 0;
    crate::eval::compile_re(&pat, flags & RE_ICASE != 0)
        .map(|re| re.newline_sensitive(newline_dot, line_anchors))
        .map_err(|e| {
            let msg = alloc::format!("{e}");
            let msg = msg.rsplit(": ").next().unwrap_or(&msg);
            err("2201B", alloc::format!("invalid regular expression: {msg}"))
        })
}

impl Cx<'_> {
    /// evaluate a predicate with `@` bound to `jb`
    pub(crate) fn nested_bool(&mut self, p: &Node, jb: &J) -> Result<Tri, Fail> {
        let saved = core::mem::replace(&mut self.current, jb.clone());
        let res = self.bool_item(p, jb);
        self.current = saved;
        res
    }

    /// a predicate used where a value is expected yields true/false/null
    pub(crate) fn append_bool(&mut self, n: &Node, st: Tri, found: Found<'_>) -> R {
        if n.next.is_none() && found.is_none() {
            return Ok(Res::Ok);
        }
        let v = match st {
            Tri::True => J::Bool(true),
            Tri::False => J::Bool(false),
            Tri::Unknown => J::Null,
        };
        self.next(n, v, found)
    }

    pub(crate) fn bool_item(&mut self, n: &Node, jb: &J) -> Result<Tri, Fail> {
        match &n.item {
            Item::Binary(Op::And, l, r) => {
                let a = self.bool_item(l, jb)?;
                if a == Tri::False {
                    return Ok(Tri::False);
                }
                let b = self.bool_item(r, jb)?;
                Ok(if b == Tri::True { a } else { b })
            }
            Item::Binary(Op::Or, l, r) => {
                let a = self.bool_item(l, jb)?;
                if a == Tri::True {
                    return Ok(Tri::True);
                }
                let b = self.bool_item(r, jb)?;
                Ok(if b == Tri::False { a } else { b })
            }
            Item::Not(a) => Ok(match self.bool_item(a, jb)? {
                Tri::True => Tri::False,
                Tri::False => Tri::True,
                Tri::Unknown => Tri::Unknown,
            }),
            Item::IsUnknown(a) => Ok(Tri::of(self.bool_item(a, jb)? == Tri::Unknown)),
            Item::Binary(Op::StartsWith, l, r) => {
                self.predicate(l, Some(r), jb, false, &mut |_, a, b| {
                    Ok(starts_with(a, b.expect("right operand")))
                })
            }
            Item::Binary(op, l, r) => {
                let op = *op;
                self.predicate(l, Some(r), jb, true, &mut |cx, a, b| {
                    cx.compare(op, a, b.expect("right operand"))
                })
            }
            Item::LikeRegex {
                expr,
                pattern,
                flags,
            } => {
                let re = compile_regex(pattern, *flags).map_err(Fail::Hard)?;
                self.predicate(expr, None, jb, false, &mut |_, a, _| {
                    Ok(match a {
                        J::Str(s) => {
                            Tri::of(crate::eval::compiled_is_match(&re, s).unwrap_or(false))
                        }
                        _ => Tri::Unknown,
                    })
                })
            }
            Item::Exists(a) => self.exists(a, jb),
            _ => unreachable!("not a predicate"),
        }
    }

    fn exists(&mut self, a: &Node, jb: &J) -> Result<Tri, Fail> {
        let saved = core::mem::replace(&mut self.throw, false);
        let res = if self.lax {
            self.exec(a, jb, None).map(|r| Tri::of(r == Res::Ok))
        } else {
            let mut vals = Vec::new();
            self.exec(a, jb, Some(&mut vals))
                .map(|_| Tri::of(!vals.is_empty()))
        };
        self.throw = saved;
        match res {
            Err(Fail::Soft) => Ok(Tri::Unknown),
            other => other,
        }
    }

    /// operands evaluated without throwing; in lax mode the first true
    /// wins, in strict mode any error makes the predicate unknown
    fn predicate(
        &mut self,
        l: &Node,
        r: Option<&Node>,
        jb: &J,
        unwrap_right: bool,
        exec: &mut dyn FnMut(&mut Self, &J, Option<&J>) -> Result<Tri, Fail>,
    ) -> Result<Tri, Fail> {
        let Some(lseq) = self.operand(l, jb, true)? else {
            return Ok(Tri::Unknown);
        };
        let rseq = match r {
            Some(r) => match self.operand(r, jb, unwrap_right)? {
                Some(s) => Some(s),
                None => return Ok(Tri::Unknown),
            },
            None => None,
        };
        let (mut error, mut found) = (false, false);
        for a in &lseq {
            let rights: Vec<Option<&J>> = match &rseq {
                Some(s) => s.iter().map(Some).collect(),
                None => alloc::vec![None],
            };
            for b in rights {
                match exec(self, a, b)? {
                    Tri::Unknown => {
                        if !self.lax {
                            return Ok(Tri::Unknown);
                        }
                        error = true;
                    }
                    Tri::True => {
                        if self.lax {
                            return Ok(Tri::True);
                        }
                        found = true;
                    }
                    Tri::False => {}
                }
            }
        }
        Ok(if found {
            Tri::True
        } else if error {
            Tri::Unknown
        } else {
            Tri::False
        })
    }

    /// None when the operand's evaluation failed
    fn operand(&mut self, n: &Node, jb: &J, unwrap: bool) -> Result<Option<Vec<J>>, Fail> {
        let saved = core::mem::replace(&mut self.throw, false);
        let res = self.exec_unwrap_result(n, jb, unwrap);
        self.throw = saved;
        match res {
            Ok(v) => Ok(Some(v)),
            Err(Fail::Soft) => Ok(None),
            Err(hard) => Err(hard),
        }
    }

    fn compare(&mut self, op: Op, a: &J, b: &J) -> Result<Tri, Fail> {
        use core::cmp::Ordering;
        let ord = match (a, b) {
            (J::Null, J::Null) => Ordering::Equal,
            (J::Null, _) | (_, J::Null) => return Ok(Tri::of(op == Op::Ne)),
            (J::Bool(x), J::Bool(y)) => x.cmp(y),
            (J::Num(x), J::Num(y)) => x.cmp(y),
            (J::Str(x), J::Str(y)) => {
                if op == Op::Eq {
                    return Ok(Tri::of(x == y));
                }
                x.as_bytes().cmp(y.as_bytes())
            }
            (J::Dt(x), J::Dt(y)) => match self.compare_datetime(x, y)? {
                Some(o) => o,
                None => return Ok(Tri::Unknown),
            },
            _ => return Ok(Tri::Unknown),
        };
        Ok(Tri::of(match op {
            Op::Eq => ord == Ordering::Equal,
            Op::Ne => ord != Ordering::Equal,
            Op::Lt => ord == Ordering::Less,
            Op::Gt => ord == Ordering::Greater,
            Op::Le => ord != Ordering::Greater,
            Op::Ge => ord != Ordering::Less,
            _ => unreachable!("not a comparison"),
        }))
    }
}

fn starts_with(a: &J, b: &J) -> Tri {
    match (a, b) {
        (J::Str(whole), J::Str(prefix)) => Tri::of(whole.starts_with(&**prefix)),
        _ => Tri::Unknown,
    }
}
