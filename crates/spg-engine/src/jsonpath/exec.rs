//! The evaluator: walks a path chain over a sequence of items with PG18's
//! lax / strict semantics (auto-unwrapping, structural error handling,
//! the silent flag and the early exit when only existence is asked).

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::bignum::BigNumeric;

use super::ast::{Item, JsonPath, Node, Op};
use super::item::J;
use super::{err, num};
use crate::eval::EvalError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Res {
    Ok,
    NotFound,
}

/// `Soft` is an error swallowed because errors are not being thrown
#[derive(Debug)]
pub(crate) enum Fail {
    Soft,
    Hard(EvalError),
}

pub(crate) type R = Result<Res, Fail>;
pub(crate) type Found<'f> = Option<&'f mut Vec<J>>;

pub(crate) trait SessionZone {
    /// seconds east of UTC at a UTC instant
    fn offset_secs(&self, utc_micros: i64) -> i32;
    /// the UTC instant a local wall time names
    fn to_utc(&self, local_micros: i64) -> i64;
    /// the current instant, for casts that need today's offset
    fn now(&self) -> i64;
    /// queue a WARNING for the client
    fn warn(&self, msg: String);
}

pub(crate) struct Cx<'a> {
    pub lax: bool,
    pub ignore_structural: bool,
    pub throw: bool,
    pub use_tz: bool,
    pub zone: Option<&'a dyn SessionZone>,
    pub(crate) root: J,
    pub current: J,
    pub(crate) vars: Option<J>,
    pub innermost: i64,
    /// (base id, container id of the base document)
    pub base: (u64, Option<usize>),
    pub next_gen_id: u64,
    pub offsets: hashbrown::HashMap<usize, Rc<hashbrown::HashMap<usize, u64>>>,
    pub generated: Vec<J>,
}

impl<'a> Cx<'a> {
    pub(crate) fn new(path: &JsonPath, root: J, vars: Option<J>, nvars: u64) -> Self {
        Self {
            lax: !path.strict,
            ignore_structural: !path.strict,
            throw: true,
            use_tz: false,
            zone: None,
            current: root.clone(),
            root,
            vars,
            innermost: -1,
            base: (0, None),
            next_gen_id: 1 + nvars,
            offsets: hashbrown::HashMap::new(),
            generated: Vec::new(),
        }
    }

    /// RETURN_ERROR: raise, or report a swallowed error
    pub(crate) fn fail<T>(&self, e: EvalError) -> Result<T, Fail> {
        if self.throw {
            Err(Fail::Hard(e))
        } else {
            Err(Fail::Soft)
        }
    }

    pub(crate) fn run(&mut self, path: &JsonPath, found: Found<'_>) -> R {
        let root = self.root.clone();
        if !self.lax && found.is_none() {
            let mut vals = Vec::new();
            self.exec(&path.root, &root, Some(&mut vals))?;
            return Ok(if vals.is_empty() {
                Res::NotFound
            } else {
                Res::Ok
            });
        }
        self.exec(&path.root, &root, found)
    }

    pub(crate) fn exec(&mut self, n: &Node, jb: &J, found: Found<'_>) -> R {
        let unwrap = self.lax;
        self.exec_opt(n, jb, found, unwrap)
    }

    /// hand `v` to the rest of the chain, or collect it
    pub(crate) fn next(&mut self, n: &Node, v: J, found: Found<'_>) -> R {
        match &n.next {
            Some(next) => self.exec(next, &v, found),
            None => {
                if let Some(f) = found {
                    f.push(v);
                }
                Ok(Res::Ok)
            }
        }
    }

    pub(crate) fn exec_opt(&mut self, n: &Node, jb: &J, found: Found<'_>, unwrap: bool) -> R {
        match &n.item {
            Item::Null => self.next(n, J::Null, found),
            Item::Bool(b) => self.next(n, J::Bool(*b), found),
            Item::Num(v) => self.next(n, J::num(v.clone()), found),
            Item::Str(s) => self.next(n, J::str(s), found),
            Item::Root => {
                let root = self.root.clone();
                let saved = core::mem::replace(&mut self.base, (0, root.container_id()));
                let res = self.next(n, root, found);
                self.base = saved;
                res
            }
            Item::Current => {
                let cur = self.current.clone();
                self.next(n, cur, found)
            }
            Item::Var(name) => self.variable(n, name, found),
            Item::Last => {
                let last = self.innermost - 1;
                self.next(n, J::num(BigNumeric::from_i128(i128::from(last), 0)), found)
            }
            Item::Binary(op @ (Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod), l, r) => {
                self.binary_arith(n, *op, l, r, jb, found)
            }
            Item::Binary(..)
            | Item::Not(_)
            | Item::IsUnknown(_)
            | Item::Exists(_)
            | Item::LikeRegex { .. } => {
                let st = self.bool_item(n, jb)?;
                self.append_bool(n, st, found)
            }
            Item::Unary(minus, a) => self.unary_arith(n, *minus, a, jb, found),
            Item::Key(k) => self.key(n, k, jb, found, unwrap),
            Item::AnyArray => self.any_array(n, jb, found),
            Item::Index(list) => self.index(n, list, jb, found),
            Item::AnyKey => self.any_key(n, jb, found, unwrap),
            Item::Any { first, last } => self.any(n, *first, *last, jb, found),
            Item::Filter(p) => {
                if unwrap && matches!(jb, J::Arr(_)) {
                    return self.unwrap_target_array(n, jb, found, false);
                }
                if self.nested_bool(p, jb)? != super::pred::Tri::True {
                    return Ok(Res::NotFound);
                }
                self.next(n, jb.clone(), found)
            }
            Item::Method(m) => self.method(n, *m, jb, found, unwrap),
            Item::Decimal(p, s) => self.decimal(n, p.as_ref(), s.as_ref(), jb, found, unwrap),
            Item::Datetime(_) | Item::Timed(..) => {
                if unwrap && matches!(jb, J::Arr(_)) {
                    return self.unwrap_target_array(n, jb, found, false);
                }
                self.datetime_method(n, jb, found)
            }
        }
    }

    fn variable(&mut self, n: &Node, name: &str, found: Found<'_>) -> R {
        let hit = match &self.vars {
            Some(J::Obj(o)) => o.iter().find(|(k, _)| &**k == name).map(|(_, v)| v.clone()),
            _ => None,
        };
        let Some(v) = hit else {
            return Err(Fail::Hard(err(
                "42704",
                alloc::format!("could not find jsonpath variable \"{name}\""),
            )));
        };
        let vars_id = self.vars.as_ref().and_then(J::container_id);
        let saved = core::mem::replace(&mut self.base, (1, vars_id));
        let res = self.next(n, v, found);
        self.base = saved;
        res
    }

    fn key(&mut self, n: &Node, k: &str, jb: &J, found: Found<'_>, unwrap: bool) -> R {
        match jb {
            J::Obj(o) => match o.iter().find(|(ek, _)| &**ek == k) {
                Some((_, v)) => {
                    let v = v.clone();
                    self.next(n, v, found)
                }
                None if !self.ignore_structural => self.fail(err(
                    "2203A",
                    alloc::format!("JSON object does not contain key \"{k}\""),
                )),
                None => Ok(Res::NotFound),
            },
            J::Arr(_) if unwrap => self.unwrap_target_array(n, jb, found, false),
            _ if !self.ignore_structural => self.fail(err(
                "2203A",
                "jsonpath member accessor can only be applied to an object",
            )),
            _ => Ok(Res::NotFound),
        }
    }

    fn any_array(&mut self, n: &Node, jb: &J, found: Found<'_>) -> R {
        match jb {
            J::Arr(_) => {
                let unwrap = self.lax;
                self.any_item(n.next.as_deref(), jb, found, 1, 1, 1, false, unwrap)
            }
            _ if self.lax => self.next(n, jb.clone(), found),
            _ if !self.ignore_structural => self.fail(err(
                "22039",
                "jsonpath wildcard array accessor can only be applied to an array",
            )),
            _ => Ok(Res::NotFound),
        }
    }

    fn any_key(&mut self, n: &Node, jb: &J, found: Found<'_>, unwrap: bool) -> R {
        match jb {
            J::Obj(_) => {
                let unwrap = self.lax;
                self.any_item(n.next.as_deref(), jb, found, 1, 1, 1, false, unwrap)
            }
            J::Arr(_) if unwrap => self.unwrap_target_array(n, jb, found, false),
            _ if !self.ignore_structural => self.fail(err(
                "2203C",
                "jsonpath wildcard member accessor can only be applied to an object",
            )),
            _ => Ok(Res::NotFound),
        }
    }

    fn any(&mut self, n: &Node, first: u32, last: u32, jb: &J, mut found: Found<'_>) -> R {
        let mut res = Ok(Res::NotFound);
        if first == 0 {
            let saved = core::mem::replace(&mut self.ignore_structural, true);
            res = self.next(n, jb.clone(), found.as_deref_mut());
            self.ignore_structural = saved;
            if matches!(res, Ok(Res::Ok)) && found.is_none() {
                return res;
            }
        }
        if jb.is_container() {
            let unwrap = self.lax;
            res = self.any_item(n.next.as_deref(), jb, found, 1, first, last, true, unwrap);
        }
        res
    }

    /// visit the children of `container` from `level` down to `last`,
    /// applying `jsp` (or collecting) at levels from `first`
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn any_item(
        &mut self,
        jsp: Option<&Node>,
        container: &J,
        mut found: Found<'_>,
        level: u32,
        first: u32,
        last: u32,
        ignore_structural: bool,
        unwrap_next: bool,
    ) -> R {
        let mut res = Res::NotFound;
        if level > last {
            return Ok(res);
        }
        for v in container.children() {
            let leaves_only = first == u32::MAX && last == u32::MAX && !v.is_container();
            if level >= first || leaves_only {
                match jsp {
                    Some(jsp) => {
                        let saved = self.ignore_structural;
                        if ignore_structural {
                            self.ignore_structural = true;
                        }
                        let r = self.exec_opt(jsp, &v, found.as_deref_mut(), unwrap_next);
                        self.ignore_structural = saved;
                        res = r?;
                        if res == Res::Ok && found.is_none() {
                            break;
                        }
                    }
                    None => match found.as_deref_mut() {
                        Some(f) => f.push(v.clone()),
                        None => return Ok(Res::Ok),
                    },
                }
            }
            if level < last && v.is_container() {
                res = self.any_item(
                    jsp,
                    &v,
                    found.as_deref_mut(),
                    level + 1,
                    first,
                    last,
                    ignore_structural,
                    unwrap_next,
                )?;
                if res == Res::Ok && found.is_none() {
                    break;
                }
            }
        }
        Ok(res)
    }

    /// apply `n` itself to every element of the array `jb`
    pub(crate) fn unwrap_target_array(
        &mut self,
        n: &Node,
        jb: &J,
        found: Found<'_>,
        unwrap: bool,
    ) -> R {
        self.any_item(Some(n), jb, found, 1, 1, 1, false, unwrap)
    }

    fn index(
        &mut self,
        n: &Node,
        list: &[(Node, Option<Node>)],
        jb: &J,
        mut found: Found<'_>,
    ) -> R {
        let size = match jb {
            J::Arr(a) => a.len() as i64,
            _ if self.lax => 1,
            _ if !self.ignore_structural => {
                return self.fail(err(
                    "22039",
                    "jsonpath array accessor can only be applied to an array",
                ));
            }
            _ => return Ok(Res::NotFound),
        };
        let saved = core::mem::replace(&mut self.innermost, size);
        let res = self.index_list(n, list, jb, size, found.as_deref_mut());
        self.innermost = saved;
        res
    }

    fn index_list(
        &mut self,
        n: &Node,
        list: &[(Node, Option<Node>)],
        jb: &J,
        size: i64,
        mut found: Found<'_>,
    ) -> R {
        let mut res = Res::NotFound;
        for (from, to) in list {
            let lo = i64::from(self.array_index(from, jb)?);
            let hi = match to {
                Some(to) => i64::from(self.array_index(to, jb)?),
                None => lo,
            };
            if !self.ignore_structural && (lo < 0 || lo > hi || hi >= size) {
                return self.fail(err("22033", "jsonpath array subscript is out of bounds"));
            }
            for i in lo.max(0)..=hi.min(size - 1) {
                let v = match jb {
                    J::Arr(a) => a[i as usize].clone(),
                    other => other.clone(),
                };
                if n.next.is_none() && found.is_none() {
                    return Ok(Res::Ok);
                }
                res = self.next(n, v, found.as_deref_mut())?;
                if res == Res::Ok && found.is_none() {
                    return Ok(res);
                }
            }
        }
        Ok(res)
    }

    fn array_index(&mut self, n: &Node, jb: &J) -> Result<i32, Fail> {
        let mut vals = Vec::new();
        self.exec(n, jb, Some(&mut vals))?;
        let num = match vals.as_slice() {
            [J::Num(v)] => v.clone(),
            _ => {
                return self.fail(err(
                    "22033",
                    "jsonpath array subscript is not a single numeric value",
                ));
            }
        };
        match num::trunc_to_i32(&num) {
            Some(i) => Ok(i),
            None => self.fail(err(
                "22033",
                "jsonpath array subscript is out of integer range",
            )),
        }
    }
}
