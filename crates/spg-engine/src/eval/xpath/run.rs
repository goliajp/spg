//! An XPath expression evaluated over a document, its errors in libxml's
//! words (PostgreSQL's DETAIL of "could not create XPath object"). Like
//! libxml, a step's prefix is looked up when the step runs, and a function
//! or variable only when its call is reached.

use alloc::string::String;
use alloc::vec::Vec;

use super::axes::{NRef, walk};
use super::dom::{Doc, Kind, XML_NS};
use super::number;
use super::syntax::{Axis, Expr, Op, Start, Step, Test};

pub(super) type E<T> = Result<T, &'static str>;

pub(super) const INVALID_TYPE: &str = "Invalid type";

#[derive(Debug)]
pub(super) enum Val {
    Set(Vec<NRef>),
    Bool(bool),
    Num(f64),
    Str(String),
}

#[derive(Clone, Copy)]
pub(super) struct Focus {
    pub node: NRef,
    pub pos: usize,
    pub size: usize,
}

pub(super) struct Ev<'a> {
    pub doc: &'a Doc,
    /// prefix → namespace, as the caller mapped them
    pub map: &'a [(String, String)],
}

/// A node test with its prefix resolved.
enum Want<'t> {
    Node,
    Text,
    Comment,
    Pi(Option<&'t str>),
    Any(Option<&'t str>),
    Name(Option<&'t str>, &'t str),
}

impl Ev<'_> {
    pub fn uri(&self, prefix: &str) -> E<&str> {
        if prefix == "xml" {
            return Ok(XML_NS);
        }
        (self.map.iter().rev())
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.as_str())
            .ok_or("Undefined namespace prefix")
    }

    pub fn string_of(&self, n: NRef) -> String {
        if n.ns > 0 {
            return self.doc.ns_nodes(n.id).swap_remove(n.ns - 1).uri;
        }
        self.doc.string_value(n.id)
    }

    pub fn to_str(&self, v: &Val) -> String {
        match v {
            Val::Set(s) => s.first().map(|&n| self.string_of(n)).unwrap_or_default(),
            Val::Bool(b) => String::from(if *b { "true" } else { "false" }),
            Val::Num(x) => number::format(*x),
            Val::Str(s) => s.clone(),
        }
    }

    pub fn to_num(&self, v: &Val) -> f64 {
        match v {
            Val::Num(x) => *x,
            Val::Bool(b) => f64::from(u8::from(*b)),
            other => number::parse_number(&self.to_str(other)),
        }
    }

    pub fn eval(&self, e: &Expr, f: Focus) -> E<Val> {
        Ok(match e {
            Expr::Or(a, b) => Val::Bool(truth(&self.eval(a, f)?) || truth(&self.eval(b, f)?)),
            Expr::And(a, b) => Val::Bool(truth(&self.eval(a, f)?) && truth(&self.eval(b, f)?)),
            Expr::Bin(op, a, b) => self.binary(*op, self.eval(a, f)?, self.eval(b, f)?),
            Expr::Neg(a) => Val::Num(-self.to_num(&self.eval(a, f)?)),
            Expr::Union(a, b) => match (self.eval(a, f)?, self.eval(b, f)?) {
                (Val::Set(mut x), Val::Set(y)) => {
                    x.extend(y);
                    x.sort_unstable();
                    x.dedup();
                    Val::Set(x)
                }
                _ => return Err(INVALID_TYPE),
            },
            Expr::Num(x) => Val::Num(*x),
            Expr::Str(s) => Val::Str(s.clone()),
            Expr::Var(_) => return Err("Undefined variable"),
            Expr::Call(name, args) => self.call(name, args, f)?,
            Expr::Filter(primary, preds) => {
                let Val::Set(set) = self.eval(primary, f)? else {
                    return Err(INVALID_TYPE);
                };
                Val::Set(self.filter(set, preds)?)
            }
            Expr::Path(start, steps) => {
                let mut set = match start {
                    Start::Root => alloc::vec![NRef::node(0)],
                    Start::Context => alloc::vec![f.node],
                    Start::Of(e) => match self.eval(e, f)? {
                        Val::Set(s) => s,
                        _ => return Err(INVALID_TYPE),
                    },
                };
                for step in steps {
                    set = self.step(&set, step)?;
                }
                Val::Set(set)
            }
        })
    }

    fn binary(&self, op: Op, a: Val, b: Val) -> Val {
        let (x, y) = match op {
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod => (self.to_num(&a), self.to_num(&b)),
            _ => return Val::Bool(self.compare(op, a, b)),
        };
        Val::Num(match op {
            Op::Add => x + y,
            Op::Sub => x - y,
            Op::Mul => x * y,
            Op::Div => x / y,
            _ => x % y,
        })
    }

    /// XPath 1.0's comparison: a node-set compares by each member's string,
    /// except against a boolean, where it is its own truth.
    fn compare(&self, op: Op, a: Val, b: Val) -> bool {
        let expand = |v: Val, against_bool: bool| match v {
            Val::Set(s) if against_bool => alloc::vec![Val::Bool(!s.is_empty())],
            Val::Set(s) => s.iter().map(|&n| Val::Str(self.string_of(n))).collect(),
            v => alloc::vec![v],
        };
        let (a_bool, b_bool) = (matches!(a, Val::Bool(_)), matches!(b, Val::Bool(_)));
        let (left, right) = (expand(a, b_bool), expand(b, a_bool));
        left.iter()
            .any(|l| right.iter().any(|r| self.atomic(op, l, r)))
    }

    fn atomic(&self, op: Op, a: &Val, b: &Val) -> bool {
        if matches!(op, Op::Eq | Op::Ne) {
            let same = match (a, b) {
                (Val::Bool(_), _) | (_, Val::Bool(_)) => truth(a) == truth(b),
                (Val::Num(_), _) | (_, Val::Num(_)) => self.to_num(a) == self.to_num(b),
                _ => self.to_str(a) == self.to_str(b),
            };
            return same == (op == Op::Eq);
        }
        let (x, y) = (self.to_num(a), self.to_num(b));
        match op {
            Op::Lt => x < y,
            Op::Le => x <= y,
            Op::Gt => x > y,
            _ => x >= y,
        }
    }

    pub fn filter(&self, set: Vec<NRef>, preds: &[Expr]) -> E<Vec<NRef>> {
        let mut set = set;
        for p in preds {
            let size = set.len();
            let mut kept = Vec::new();
            for (i, &n) in set.iter().enumerate() {
                let focus = Focus {
                    node: n,
                    pos: i + 1,
                    size,
                };
                let keep = match self.eval(p, focus)? {
                    Val::Num(x) => x == (i + 1) as f64,
                    v => truth(&v),
                };
                if keep {
                    kept.push(n);
                }
            }
            set = kept;
        }
        Ok(set)
    }

    fn step(&self, set: &[NRef], step: &Step) -> E<Vec<NRef>> {
        let want = match &step.test {
            Test::Node => Want::Node,
            Test::Text => Want::Text,
            Test::Comment => Want::Comment,
            Test::Pi(t) => Want::Pi(t.as_deref()),
            Test::Any(None) => Want::Any(None),
            Test::Any(Some(p)) => Want::Any(Some(self.uri(p)?)),
            Test::Name(None, l) => Want::Name(None, l),
            Test::Name(Some(p), l) => Want::Name(Some(self.uri(p)?), l),
        };
        let mut out = Vec::new();
        for &n in set {
            let found: Vec<NRef> = (walk(self.doc, n, step.axis).into_iter())
                .filter(|&m| self.matches(m, step.axis, &want))
                .collect();
            out.extend(self.filter(found, &step.preds)?);
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    fn matches(&self, n: NRef, axis: Axis, want: &Want<'_>) -> bool {
        if n.ns > 0 {
            let prefix = self.doc.ns_nodes(n.id).swap_remove(n.ns - 1).prefix;
            return match want {
                // `node()` keeps a namespace node on any axis that reaches it
                Want::Node => true,
                Want::Any(None) => axis == Axis::Namespace,
                Want::Name(None, l) => axis == Axis::Namespace && prefix.as_deref() == Some(*l),
                _ => false,
            };
        }
        let kind = self.doc.kind(n.id);
        let name = match kind {
            Kind::Element(name, _) if !matches!(axis, Axis::Attribute | Axis::Namespace) => {
                Some(name)
            }
            Kind::Attribute(name, ..) if axis == Axis::Attribute => Some(name),
            _ => None,
        };
        match want {
            Want::Node => true,
            Want::Text => matches!(kind, Kind::Text(_) | Kind::CData(_)),
            Want::Comment => matches!(kind, Kind::Comment(_)),
            Want::Pi(t) => matches!(kind, Kind::Pi(target, _) if t.is_none_or(|t| t == target)),
            Want::Any(uri) => {
                name.is_some_and(|nm| uri.is_none_or(|u| nm.uri.as_deref() == Some(u)))
            }
            Want::Name(uri, l) => {
                name.is_some_and(|nm| nm.local == *l && nm.uri.as_deref() == *uri)
            }
        }
    }
}

pub(super) fn truth(v: &Val) -> bool {
    match v {
        Val::Set(s) => !s.is_empty(),
        Val::Bool(b) => *b,
        Val::Num(x) => *x != 0.0 && !x.is_nan(),
        Val::Str(s) => !s.is_empty(),
    }
}
