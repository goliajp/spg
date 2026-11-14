//! An XPath 1.0 expression read into a tree. The refusals carry libxml's
//! words, which PostgreSQL shows as the DETAIL of "invalid XPath expression".

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

pub(super) use super::ast::{Axis, Expr, Op, Start, Step, Test};

use super::number::parse_digits;
use super::parse::{is_name_char, is_name_start};

const INVALID: &str = "Invalid expression";

type R<T> = Result<T, &'static str>;

struct X<'a> {
    s: &'a str,
    pos: usize,
}

pub(super) fn compile(src: &str) -> R<Expr> {
    let mut x = X { s: src, pos: 0 };
    let e = x.or()?;
    x.ws();
    if x.pos < src.len() {
        return Err(INVALID);
    }
    Ok(e)
}

fn axis_named(name: &str) -> Option<Axis> {
    Some(match name {
        "ancestor" => Axis::Ancestor,
        "ancestor-or-self" => Axis::AncestorOrSelf,
        "attribute" => Axis::Attribute,
        "child" => Axis::Child,
        "descendant" => Axis::Descendant,
        "descendant-or-self" => Axis::DescendantOrSelf,
        "following" => Axis::Following,
        "following-sibling" => Axis::FollowingSibling,
        "namespace" => Axis::Namespace,
        "parent" => Axis::Parent,
        "preceding" => Axis::Preceding,
        "preceding-sibling" => Axis::PrecedingSibling,
        "self" => Axis::Itself,
        _ => return None,
    })
}

impl X<'_> {
    fn rest(&self) -> &str {
        &self.s[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn ws(&mut self) {
        let r = self.rest();
        self.pos += r.len() - r.trim_start_matches([' ', '\t', '\n', '\r']).len();
    }

    fn eat(&mut self, lit: &str) -> bool {
        self.ws();
        let hit = self.rest().starts_with(lit);
        if hit {
            self.pos += lit.len();
        }
        hit
    }

    /// An operator name, not the start of a longer name.
    fn word(&mut self, w: &str) -> bool {
        self.ws();
        let r = self.rest();
        let hit = r.starts_with(w) && !r[w.len()..].starts_with(is_name_char);
        if hit {
            self.pos += w.len();
        }
        hit
    }

    /// An NCName at the cursor.
    fn ncname(&mut self) -> Option<String> {
        let src = self.s;
        let r = &src[self.pos..];
        if !r.starts_with(|c: char| is_name_start(c) && c != ':') {
            return None;
        }
        let len = r
            .find(|c: char| !is_name_char(c) || c == ':')
            .unwrap_or(r.len());
        self.pos += len;
        Some(String::from(&r[..len]))
    }

    fn or(&mut self) -> R<Expr> {
        let mut e = self.and()?;
        while self.word("or") {
            e = Expr::Or(Box::new(e), Box::new(self.and()?));
        }
        Ok(e)
    }

    fn and(&mut self) -> R<Expr> {
        let mut e = self.equality()?;
        while self.word("and") {
            e = Expr::And(Box::new(e), Box::new(self.equality()?));
        }
        Ok(e)
    }

    fn equality(&mut self) -> R<Expr> {
        let mut e = self.relational()?;
        loop {
            let op = if self.eat("!=") {
                Op::Ne
            } else if self.eat("=") {
                Op::Eq
            } else {
                return Ok(e);
            };
            e = Expr::Bin(op, Box::new(e), Box::new(self.relational()?));
        }
    }

    fn relational(&mut self) -> R<Expr> {
        let mut e = self.additive()?;
        loop {
            let op = if self.eat("<=") {
                Op::Le
            } else if self.eat("<") {
                Op::Lt
            } else if self.eat(">=") {
                Op::Ge
            } else if self.eat(">") {
                Op::Gt
            } else {
                return Ok(e);
            };
            e = Expr::Bin(op, Box::new(e), Box::new(self.additive()?));
        }
    }

    fn additive(&mut self) -> R<Expr> {
        let mut e = self.multiplicative()?;
        loop {
            let op = if self.eat("+") {
                Op::Add
            } else if self.eat("-") {
                Op::Sub
            } else {
                return Ok(e);
            };
            e = Expr::Bin(op, Box::new(e), Box::new(self.multiplicative()?));
        }
    }

    fn multiplicative(&mut self) -> R<Expr> {
        let mut e = self.unary()?;
        loop {
            let op = if self.eat("*") {
                Op::Mul
            } else if self.word("div") {
                Op::Div
            } else if self.word("mod") {
                Op::Mod
            } else {
                return Ok(e);
            };
            e = Expr::Bin(op, Box::new(e), Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> R<Expr> {
        if self.eat("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        let mut e = self.path()?;
        while self.eat("|") {
            e = Expr::Union(Box::new(e), Box::new(self.path()?));
        }
        Ok(e)
    }

    /// Whether a function call starts here: a name, then `(`, the name not
    /// a node type.
    fn at_call(&self) -> bool {
        let mut probe = X {
            s: self.s,
            pos: self.pos,
        };
        let Some(first) = probe.ncname() else {
            return false;
        };
        if probe.rest().starts_with(':') {
            probe.pos += 1;
            if probe.ncname().is_none() {
                return false;
            }
        }
        probe.ws();
        probe.rest().starts_with('(')
            && !matches!(
                first.as_str(),
                "node" | "text" | "comment" | "processing-instruction"
            )
    }

    fn path(&mut self) -> R<Expr> {
        self.ws();
        let r = self.rest();
        let filter = r.starts_with(['$', '(', '"', '\''])
            || r.starts_with(|c: char| c.is_ascii_digit())
            || (r.starts_with('.') && r[1..].starts_with(|c: char| c.is_ascii_digit()))
            || self.at_call();
        if filter {
            let primary = self.primary()?;
            let preds = self.predicates()?;
            let e = if preds.is_empty() {
                primary
            } else {
                Expr::Filter(Box::new(primary), preds)
            };
            self.ws();
            if !self.rest().starts_with('/') {
                return Ok(e);
            }
            let mut steps = Vec::new();
            self.more_steps(&mut steps)?;
            return Ok(Expr::Path(Start::Of(Box::new(e)), steps));
        }
        let mut steps = Vec::new();
        if self.rest().starts_with('/') {
            let deep = self.rest().starts_with("//");
            self.pos += 1 + usize::from(deep);
            if deep {
                steps.push(any_descendant());
            } else {
                self.ws();
                if !self
                    .rest()
                    .starts_with(|c: char| is_name_start(c) || matches!(c, '*' | '@' | '.'))
                {
                    return Ok(Expr::Path(Start::Root, steps));
                }
            }
            self.step(&mut steps)?;
            self.more_steps(&mut steps)?;
            return Ok(Expr::Path(Start::Root, steps));
        }
        self.step(&mut steps)?;
        self.more_steps(&mut steps)?;
        Ok(Expr::Path(Start::Context, steps))
    }

    fn more_steps(&mut self, steps: &mut Vec<Step>) -> R<()> {
        loop {
            self.ws();
            if self.rest().starts_with("//") {
                self.pos += 2;
                steps.push(any_descendant());
            } else if self.rest().starts_with('/') {
                self.pos += 1;
            } else {
                return Ok(());
            }
            self.step(steps)?;
        }
    }

    fn step(&mut self, steps: &mut Vec<Step>) -> R<()> {
        self.ws();
        let simple = |axis| Step {
            axis,
            test: Test::Node,
            preds: Vec::new(),
        };
        if self.rest().starts_with("..") {
            self.pos += 2;
            steps.push(simple(Axis::Parent));
            return Ok(());
        }
        if self.rest().starts_with('.') {
            self.pos += 1;
            steps.push(simple(Axis::Itself));
            return Ok(());
        }
        let mut axis = Axis::Child;
        if self.rest().starts_with('@') {
            self.pos += 1;
            axis = Axis::Attribute;
        } else {
            let save = self.pos;
            if let Some(name) = self.ncname() {
                self.ws();
                if self.rest().starts_with("::") {
                    self.pos += 2;
                    axis = axis_named(&name).ok_or(INVALID)?;
                } else {
                    self.pos = save;
                }
            }
        }
        self.ws();
        let test = self.node_test()?;
        let preds = self.predicates()?;
        steps.push(Step { axis, test, preds });
        Ok(())
    }

    fn node_test(&mut self) -> R<Test> {
        if self.rest().starts_with('*') {
            self.pos += 1;
            return Ok(Test::Any(None));
        }
        let name = self.ncname().ok_or(INVALID)?;
        let save = self.pos;
        self.ws();
        if self.rest().starts_with(':') && !self.rest().starts_with("::") {
            self.pos += 1;
            if self.rest().starts_with('*') {
                self.pos += 1;
                return Ok(Test::Any(Some(name)));
            }
            let local = self.ncname().ok_or(INVALID)?;
            return Ok(Test::Name(Some(name), local));
        }
        if !self.rest().starts_with('(') {
            self.pos = save;
            return Ok(Test::Name(None, name));
        }
        self.pos += 1;
        self.ws();
        let test = match name.as_str() {
            "node" => Test::Node,
            "text" => Test::Text,
            "comment" => Test::Comment,
            "processing-instruction" => {
                let target = if self.rest().starts_with(['"', '\'']) {
                    Some(self.literal()?)
                } else if self.rest().starts_with(')') {
                    None
                } else {
                    return Err("Start of literal\nInvalid expression");
                };
                Test::Pi(target)
            }
            _ => return Err(INVALID),
        };
        if !self.eat(")") {
            return Err("Missing closing curly brace");
        }
        Ok(test)
    }

    fn predicates(&mut self) -> R<Vec<Expr>> {
        let mut preds = Vec::new();
        while self.eat("[") {
            preds.push(self.or()?);
            if !self.eat("]") {
                return Err("Invalid predicate");
            }
        }
        Ok(preds)
    }

    fn literal(&mut self) -> R<String> {
        let q = self.peek().ok_or(INVALID)?;
        let body = &self.rest()[1..];
        let end = body.find(q).ok_or("Unfinished literal")?;
        let lit = String::from(&body[..end]);
        self.pos += end + 2;
        Ok(lit)
    }

    fn qname(&mut self) -> Option<String> {
        let mut name = self.ncname()?;
        if self.rest().starts_with(':') {
            self.pos += 1;
            name.push(':');
            name.push_str(&self.ncname()?);
        }
        Some(name)
    }

    fn primary(&mut self) -> R<Expr> {
        self.ws();
        match self.peek() {
            Some('$') => {
                self.pos += 1;
                let name = self.qname().ok_or("Expected $ for variable reference")?;
                Ok(Expr::Var(name))
            }
            Some('(') => {
                self.pos += 1;
                let e = self.or()?;
                if !self.eat(")") {
                    return Err(INVALID);
                }
                Ok(e)
            }
            Some('"' | '\'') => Ok(Expr::Str(self.literal()?)),
            Some(c) if c.is_ascii_digit() || c == '.' => {
                let (v, used) = parse_digits(self.rest());
                self.pos += used;
                Ok(Expr::Num(v))
            }
            _ => {
                let name = self.qname().ok_or(INVALID)?;
                if !self.eat("(") {
                    return Err(INVALID);
                }
                let mut args = Vec::new();
                self.ws();
                // libxml takes a call left open at the very end as complete
                if self.pos < self.s.len() && !self.eat(")") {
                    loop {
                        args.push(self.or()?);
                        if self.eat(")") {
                            break;
                        }
                        if !self.eat(",") {
                            return Err(INVALID);
                        }
                    }
                }
                Ok(Expr::Call(name, args))
            }
        }
    }
}

fn any_descendant() -> Step {
    Step {
        axis: Axis::DescendantOrSelf,
        test: Test::Node,
        preds: Vec::new(),
    }
}
