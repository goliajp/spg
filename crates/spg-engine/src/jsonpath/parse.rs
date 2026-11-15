//! Recursive-descent parser for jsonpath text. Error positions follow the
//! LR parser PG uses: a syntax error names the first token that cannot
//! continue a valid prefix.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::ast::{Item, JsonPath, Node, Op, RE_DOTALL, RE_ICASE, RE_MLINE, RE_QUOTE};
use super::lex::{Kw, Lexer, Tok, Token};
use super::{JpError, err, syntax_at};

/// what a sub-parse produced: a value expression, a predicate, or a
/// parenthesized predicate (which may still take accessors)
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Expr,
    Pred,
    ParenPred,
}

pub(super) struct Parser<'a> {
    pub(super) lx: Lexer<'a>,
    pub(super) tok: Token,
}

pub(crate) fn parse(input: &str) -> Result<JsonPath, JpError> {
    let chars: Vec<char> = input.chars().collect();
    let mut lx = Lexer::new(&chars);
    let tok = lx.next()?;
    if matches!(tok.tok, Tok::End) {
        return Err(err(
            "22P02",
            alloc::format!("invalid input syntax for type jsonpath: \"{input}\""),
        ));
    }
    let mut p = Parser { lx, tok };
    let strict = match p.tok.tok {
        Tok::Name(_, Some(Kw::Strict)) => {
            p.bump()?;
            true
        }
        Tok::Name(_, Some(Kw::Lax)) => {
            p.bump()?;
            false
        }
        _ => false,
    };
    let (root, _) = p.or_level()?;
    if !matches!(p.tok.tok, Tok::End) {
        return Err(p.fail());
    }
    check_placement(&root, false, false)?;
    Ok(JsonPath { strict, root })
}

/// `@` only inside filters, `last` only inside array subscripts
fn check_placement(n: &Node, in_filter: bool, in_subscript: bool) -> Result<(), JpError> {
    let sub = |c: &Node| check_placement(c, in_filter, in_subscript);
    match &n.item {
        Item::Current if !in_filter => {
            return Err(err("42601", "@ is not allowed in root expressions"));
        }
        Item::Last if !in_subscript => {
            return Err(err("42601", "LAST is allowed only in array subscripts"));
        }
        Item::Binary(_, l, r) => {
            sub(l)?;
            sub(r)?;
        }
        Item::Unary(_, a)
        | Item::Not(a)
        | Item::IsUnknown(a)
        | Item::Exists(a)
        | Item::LikeRegex { expr: a, .. } => sub(a)?,
        Item::Filter(a) => check_placement(a, true, in_subscript)?,
        Item::Index(list) => {
            for (from, to) in list {
                check_placement(from, in_filter, true)?;
                if let Some(to) = to {
                    check_placement(to, in_filter, true)?;
                }
            }
        }
        _ => {}
    }
    match &n.next {
        Some(next) => sub(next),
        None => Ok(()),
    }
}

fn binary(op: Op, l: Node, r: Node) -> Node {
    Node::leaf(Item::Binary(op, Box::new(l), Box::new(r)))
}

impl Parser<'_> {
    pub(super) fn bump(&mut self) -> Result<Token, JpError> {
        let next = self.lx.next()?;
        Ok(core::mem::replace(&mut self.tok, next))
    }

    pub(super) fn fail(&self) -> JpError {
        syntax_at("syntax error", self.tok.near.clone())
    }

    pub(super) fn is_op(&self, op: &str) -> bool {
        matches!(self.tok.tok, Tok::Op(o) if o == op)
    }

    pub(super) fn is_kw(&self, kw: Kw) -> bool {
        matches!(self.tok.tok, Tok::Name(_, Some(k)) if k == kw)
    }

    pub(super) fn expect_op(&mut self, op: &str) -> Result<(), JpError> {
        if !self.is_op(op) {
            return Err(self.fail());
        }
        self.bump()?;
        Ok(())
    }

    pub(super) fn need_pred(&self, k: Kind) -> Result<(), JpError> {
        if k == Kind::Expr {
            return Err(self.fail());
        }
        Ok(())
    }

    pub(super) fn need_expr(&self, k: Kind) -> Result<(), JpError> {
        if k != Kind::Expr {
            return Err(self.fail());
        }
        Ok(())
    }

    pub(super) fn or_level(&mut self) -> Result<(Node, Kind), JpError> {
        let (mut l, mut k) = self.and_level()?;
        while self.is_op("||") {
            self.need_pred(k)?;
            self.bump()?;
            let (r, rk) = self.and_level()?;
            self.need_pred(rk)?;
            l = binary(Op::Or, l, r);
            k = Kind::Pred;
        }
        Ok((l, k))
    }

    fn and_level(&mut self) -> Result<(Node, Kind), JpError> {
        let (mut l, mut k) = self.not_level()?;
        while self.is_op("&&") {
            self.need_pred(k)?;
            self.bump()?;
            let (r, rk) = self.not_level()?;
            self.need_pred(rk)?;
            l = binary(Op::And, l, r);
            k = Kind::Pred;
        }
        Ok((l, k))
    }

    fn not_level(&mut self) -> Result<(Node, Kind), JpError> {
        if !self.is_op("!") {
            return self.cmp_level();
        }
        self.bump()?;
        let inner = if self.is_kw(Kw::Exists) {
            self.exists()?
        } else {
            self.expect_op("(")?;
            let (inner, k) = self.or_level()?;
            self.need_pred(k)?;
            self.expect_op(")")?;
            inner
        };
        Ok((Node::leaf(Item::Not(Box::new(inner))), Kind::Pred))
    }

    fn exists(&mut self) -> Result<Node, JpError> {
        self.bump()?;
        self.expect_op("(")?;
        let (arg, k) = self.additive()?;
        self.need_expr(k)?;
        self.expect_op(")")?;
        Ok(Node::leaf(Item::Exists(Box::new(arg))))
    }

    fn cmp_level(&mut self) -> Result<(Node, Kind), JpError> {
        if self.is_kw(Kw::Exists) {
            return Ok((self.exists()?, Kind::Pred));
        }
        let (l, k) = self.additive()?;
        if k != Kind::Expr {
            return Ok((l, Kind::Pred));
        }
        let op = match self.tok.tok {
            Tok::Op("==") => Op::Eq,
            Tok::Op("!=" | "<>") => Op::Ne,
            Tok::Op("<") => Op::Lt,
            Tok::Op(">") => Op::Gt,
            Tok::Op("<=") => Op::Le,
            Tok::Op(">=") => Op::Ge,
            Tok::Name(_, Some(Kw::Starts)) => return self.starts_with(l),
            Tok::Name(_, Some(Kw::LikeRegex)) => return self.like_regex(l),
            _ => return Ok((l, Kind::Expr)),
        };
        self.bump()?;
        let (r, rk) = self.additive()?;
        self.need_expr(rk)?;
        Ok((binary(op, l, r), Kind::Pred))
    }

    fn starts_with(&mut self, l: Node) -> Result<(Node, Kind), JpError> {
        self.bump()?;
        if !self.is_kw(Kw::With) {
            return Err(self.fail());
        }
        self.bump()?;
        let r = match &self.tok.tok {
            Tok::Str(s) => Item::Str(s.clone()),
            Tok::Var(v) => Item::Var(v.clone()),
            _ => return Err(self.fail()),
        };
        self.bump()?;
        Ok((binary(Op::StartsWith, l, Node::leaf(r)), Kind::Pred))
    }

    fn like_regex(&mut self, l: Node) -> Result<(Node, Kind), JpError> {
        self.bump()?;
        let Tok::Str(pattern) = self.tok.tok.clone() else {
            return Err(self.fail());
        };
        self.bump()?;
        let mut flags = 0u8;
        if self.is_kw(Kw::Flag) {
            self.bump()?;
            let Tok::Str(text) = self.tok.tok.clone() else {
                return Err(self.fail());
            };
            let mut wspace = false;
            for c in text.chars() {
                match c {
                    'i' => flags |= RE_ICASE,
                    's' => flags |= RE_DOTALL,
                    'm' => flags |= RE_MLINE,
                    'q' => flags |= RE_QUOTE,
                    'x' => wspace = true,
                    other => {
                        return Err(err(
                            "42601",
                            alloc::format!(
                                "invalid input syntax for type jsonpath DETAIL: Unrecognized flag character \"{other}\" in LIKE_REGEX predicate."
                            ),
                        ));
                    }
                }
            }
            if wspace {
                return Err(err(
                    "0A000",
                    "XQuery \"x\" flag (expanded regular expressions) is not implemented",
                ));
            }
            self.bump()?;
        }
        super::pred::compile_regex(&pattern, flags)?;
        let item = Item::LikeRegex {
            expr: Box::new(l),
            pattern,
            flags,
        };
        Ok((Node::leaf(item), Kind::Pred))
    }

    pub(super) fn additive(&mut self) -> Result<(Node, Kind), JpError> {
        let (mut l, k) = self.multiplicative()?;
        if k != Kind::Expr {
            return Ok((l, k));
        }
        loop {
            let op = match self.tok.tok {
                Tok::Op("+") => Op::Add,
                Tok::Op("-") => Op::Sub,
                _ => return Ok((l, Kind::Expr)),
            };
            self.bump()?;
            let (r, rk) = self.multiplicative()?;
            self.need_expr(rk)?;
            l = binary(op, l, r);
        }
    }

    fn multiplicative(&mut self) -> Result<(Node, Kind), JpError> {
        let (mut l, k) = self.unary()?;
        if k != Kind::Expr {
            return Ok((l, k));
        }
        loop {
            let op = match self.tok.tok {
                Tok::Op("*") => Op::Mul,
                Tok::Op("/") => Op::Div,
                Tok::Op("%") => Op::Mod,
                _ => return Ok((l, Kind::Expr)),
            };
            self.bump()?;
            let (r, rk) = self.unary()?;
            self.need_expr(rk)?;
            l = binary(op, l, r);
        }
    }

    fn unary(&mut self) -> Result<(Node, Kind), JpError> {
        let minus = match self.tok.tok {
            Tok::Op("-") => true,
            Tok::Op("+") => false,
            _ => return self.postfix(),
        };
        self.bump()?;
        let (a, k) = self.unary()?;
        self.need_expr(k)?;
        // a sign on a bare numeric literal folds into the literal
        let node = match a {
            Node {
                item: Item::Num(v),
                next: None,
            } => Node::leaf(Item::Num(if minus { v.neg() } else { v })),
            a => Node::leaf(Item::Unary(minus, Box::new(a))),
        };
        Ok((node, Kind::Expr))
    }

    fn postfix(&mut self) -> Result<(Node, Kind), JpError> {
        let (mut node, mut k) = self.primary()?;
        if k == Kind::Pred {
            return Ok((node, k));
        }
        while self.is_op(".") || self.is_op("[") || self.is_op("?") {
            let acc = self.accessor()?;
            node.push(acc);
            k = Kind::Expr;
        }
        Ok((node, k))
    }

    fn primary(&mut self) -> Result<(Node, Kind), JpError> {
        let item = match &self.tok.tok {
            Tok::Op("$") => Item::Root,
            Tok::Op("@") => Item::Current,
            Tok::Name(_, Some(Kw::Last)) => Item::Last,
            Tok::Name(_, Some(Kw::Null)) => Item::Null,
            Tok::Name(_, Some(Kw::True)) => Item::Bool(true),
            Tok::Name(_, Some(Kw::False)) => Item::Bool(false),
            Tok::Var(v) => Item::Var(v.clone()),
            Tok::Str(s) => Item::Str(s.clone()),
            Tok::Num { value, .. } => Item::Num(value.clone()),
            Tok::Op("(") => return self.paren(),
            _ => return Err(self.fail()),
        };
        self.bump()?;
        Ok((Node::leaf(item), Kind::Expr))
    }

    fn paren(&mut self) -> Result<(Node, Kind), JpError> {
        self.bump()?;
        let (inner, k) = self.or_level()?;
        self.expect_op(")")?;
        if k == Kind::Expr {
            return Ok((inner, Kind::Expr));
        }
        if self.is_kw(Kw::Is) {
            self.bump()?;
            if !self.is_kw(Kw::Unknown) {
                return Err(self.fail());
            }
            self.bump()?;
            return Ok((Node::leaf(Item::IsUnknown(Box::new(inner))), Kind::Pred));
        }
        Ok((inner, Kind::ParenPred))
    }
}
