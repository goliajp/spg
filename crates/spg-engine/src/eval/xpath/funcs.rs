//! XPath 1.0's core function library. The arguments are evaluated before
//! the name is looked up or the count checked, as libxml does.

use alloc::string::String;
use alloc::vec::Vec;

use super::axes::NRef;
use super::dom::Kind;
use super::run::{E, Ev, Focus, INVALID_TYPE, Val, truth};
use super::syntax::Expr;

const ARITY: &str = "Invalid number of arguments";

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// XPath's `round`: halves go up, and what rounds to zero from below is -0.
pub(super) fn round(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let r = (x + 0.5).floor();
    if r == 0.0 && x < 0.0 { -0.0 } else { r }
}

impl Ev<'_> {
    pub fn call(&self, name: &str, args: &[Expr], f: Focus) -> E<Val> {
        let vals = (args.iter())
            .map(|a| self.eval(a, f))
            .collect::<E<Vec<Val>>>()?;
        if let Some((prefix, _)) = name.split_once(':') {
            self.uri(prefix)?;
            return Err("Unregistered function");
        }
        let n = vals.len();
        check_arity(name, n)?;
        let s = |i: usize| self.to_str(&vals[i]);
        let x = |i: usize| self.to_num(&vals[i]);
        // the argument as a string, or the context node's string-value
        let s_or_ctx = || {
            vals.first()
                .map_or_else(|| self.string_of(f.node), |v| self.to_str(v))
        };
        Ok(match name {
            "last" => Val::Num(f.size as f64),
            "position" => Val::Num(f.pos as f64),
            "true" => Val::Bool(true),
            "false" => Val::Bool(false),
            "count" => Val::Num(set(&vals[0])?.len() as f64),
            "sum" => Val::Num(
                set(&vals[0])?
                    .iter()
                    .fold(0.0, |t, &m| t + self.to_num(&Val::Str(self.string_of(m)))),
            ),
            "boolean" => Val::Bool(truth(&vals[0])),
            "not" => Val::Bool(!truth(&vals[0])),
            "floor" => Val::Num(x(0).floor()),
            "ceiling" => Val::Num(x(0).ceil()),
            "round" => Val::Num(round(x(0))),
            "number" => Val::Num(vals.first().map_or_else(
                || self.to_num(&Val::Set(alloc::vec![f.node])),
                |v| self.to_num(v),
            )),
            "string" => Val::Str(s_or_ctx()),
            "string-length" => Val::Num(s_or_ctx().chars().count() as f64),
            "normalize-space" => Val::Str(
                s_or_ctx()
                    .split(is_blank)
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            "local-name" | "namespace-uri" | "name" => {
                Val::Str(self.naming(name, vals.first(), f)?)
            }
            "concat" => Val::Str((0..n).map(s).collect()),
            "starts-with" => Val::Bool(s(0).starts_with(&s(1))),
            "contains" => Val::Bool(s(0).contains(&s(1))),
            "substring-before" => Val::Str(
                s(0).find(&s(1))
                    .map(|i| String::from(&s(0)[..i]))
                    .unwrap_or_default(),
            ),
            "substring-after" => {
                let (h, needle) = (s(0), s(1));
                Val::Str(
                    h.find(&needle)
                        .map(|i| String::from(&h[i + needle.len()..]))
                        .unwrap_or_default(),
                )
            }
            "substring" => Val::Str(substring(&s(0), x(1), (n == 3).then(|| x(2)))),
            "translate" => Val::Str(translate(&s(0), &s(1), &s(2))),
            "lang" => Val::Bool(self.lang(f.node, &s(0))),
            _ => Val::Set(self.id(&vals[0])),
        })
    }

    fn naming(&self, func: &str, arg: Option<&Val>, f: Focus) -> E<String> {
        let node = match arg {
            None => Some(f.node),
            Some(v) => set(v)?.first().copied(),
        };
        let Some(n) = node else {
            return Ok(String::new());
        };
        if n.ns > 0 {
            let prefix = self.doc.ns_nodes(n.id).swap_remove(n.ns - 1).prefix;
            return Ok(if func == "namespace-uri" {
                String::new()
            } else {
                prefix.unwrap_or_default()
            });
        }
        Ok(match self.doc.kind(n.id) {
            Kind::Element(nm, _) | Kind::Attribute(nm, ..) => match func {
                "local-name" => nm.local.clone(),
                "name" => nm.qualified(),
                _ => nm.uri.clone().unwrap_or_default(),
            },
            Kind::Pi(target, _) if func != "namespace-uri" => target.clone(),
            _ => String::new(),
        })
    }

    fn lang(&self, n: NRef, want: &str) -> bool {
        if n.ns > 0 {
            return false;
        }
        self.doc.lang(n.id).is_some_and(|l| {
            l.len() >= want.len()
                && l.is_char_boundary(want.len())
                && l[..want.len()].eq_ignore_ascii_case(want)
                && (l.len() == want.len() || l[want.len()..].starts_with('-'))
        })
    }

    fn id(&self, v: &Val) -> Vec<NRef> {
        let text = match v {
            Val::Set(s) => s
                .iter()
                .map(|&n| self.string_of(n))
                .collect::<Vec<_>>()
                .join(" "),
            other => self.to_str(other),
        };
        let mut out: Vec<NRef> = (text.split(is_blank))
            .filter_map(|tok| self.doc.ids.iter().find(|(k, _)| k == tok))
            .map(|&(_, e)| NRef::node(e))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// The library's argument counts; a name outside it is unregistered.
fn check_arity(name: &str, n: usize) -> E<()> {
    let ok = match name {
        "last" | "position" | "true" | "false" => n == 0,
        "count" | "sum" | "boolean" | "not" | "lang" | "floor" | "ceiling" | "round" | "id" => {
            n == 1
        }
        "local-name" | "namespace-uri" | "name" | "string" | "string-length"
        | "normalize-space" | "number" => n <= 1,
        "starts-with" | "contains" | "substring-before" | "substring-after" => n == 2,
        "substring" => n == 2 || n == 3,
        "translate" => n == 3,
        "concat" => n >= 2,
        _ => return Err("Unregistered function"),
    };
    if ok { Ok(()) } else { Err(ARITY) }
}

fn set(v: &Val) -> E<&[NRef]> {
    match v {
        Val::Set(s) => Ok(s),
        _ => Err(INVALID_TYPE),
    }
}

fn substring(s: &str, start: f64, len: Option<f64>) -> String {
    let from = round(start);
    let to = len.map(|l| from + round(l));
    (s.chars().enumerate())
        .filter(|&(i, _)| {
            let p = (i + 1) as f64;
            p >= from && to.is_none_or(|t| p < t)
        })
        .map(|(_, c)| c)
        .collect()
}

fn translate(s: &str, from: &str, to: &str) -> String {
    let from: Vec<char> = from.chars().collect();
    let to: Vec<char> = to.chars().collect();
    (s.chars())
        .filter_map(|c| match from.iter().position(|&f| f == c) {
            Some(i) => to.get(i).copied(),
            None => Some(c),
        })
        .collect()
}
