//! Accessor syntax after a path primary: `.key`, `.*`, `.**{..}`,
//! `[subscripts]`, `?(filter)` and the item methods with their arguments.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_storage::bignum::BigNumeric;

use super::ast::{Item, Method, Node, TimeKind};
use super::lex::{Kw, Tok};
use super::parse::Parser;
use super::{JpError, err};

impl Parser<'_> {
    pub(super) fn accessor(&mut self) -> Result<Node, JpError> {
        if self.is_op("?") {
            self.bump()?;
            self.expect_op("(")?;
            let (p, k) = self.or_level()?;
            self.need_pred(k)?;
            self.expect_op(")")?;
            return Ok(Node::leaf(Item::Filter(Box::new(p))));
        }
        if self.is_op("[") {
            return self.subscript();
        }
        self.bump()?;
        let item = match self.tok.tok.clone() {
            Tok::Op("*") => {
                self.bump()?;
                Item::AnyKey
            }
            Tok::Op("**") => {
                self.bump()?;
                self.any_levels()?
            }
            Tok::Str(s) => {
                self.bump()?;
                Item::Key(s)
            }
            Tok::Name(name, kw) => {
                self.bump()?;
                match kw {
                    Some(kw) if self.is_op("(") => match method_of(kw) {
                        Some(m) => self.method(m)?,
                        None => Item::Key(name),
                    },
                    _ => Item::Key(name),
                }
            }
            _ => return Err(self.fail()),
        };
        Ok(Node::leaf(item))
    }

    fn subscript(&mut self) -> Result<Node, JpError> {
        self.bump()?;
        if self.is_op("*") {
            self.bump()?;
            self.expect_op("]")?;
            return Ok(Node::leaf(Item::AnyArray));
        }
        let mut list = Vec::new();
        loop {
            let (from, k) = self.additive()?;
            self.need_expr(k)?;
            let to = if self.is_kw(Kw::To) {
                self.bump()?;
                let (to, k) = self.additive()?;
                self.need_expr(k)?;
                Some(to)
            } else {
                None
            };
            list.push((from, to));
            if self.is_op(",") {
                self.bump()?;
                continue;
            }
            self.expect_op("]")?;
            return Ok(Node::leaf(Item::Index(list)));
        }
    }

    fn any_levels(&mut self) -> Result<Item, JpError> {
        if !self.is_op("{") {
            return Ok(Item::Any {
                first: 0,
                last: u32::MAX,
            });
        }
        self.bump()?;
        let first = self.any_level()?;
        let last = if self.is_kw(Kw::To) {
            self.bump()?;
            self.any_level()?
        } else {
            first
        };
        self.expect_op("}")?;
        Ok(Item::Any { first, last })
    }

    fn any_level(&mut self) -> Result<u32, JpError> {
        let level = match &self.tok.tok {
            Tok::Name(_, Some(Kw::Last)) => u32::MAX,
            Tok::Num { value, int: true } => {
                let text = self.tok.near.clone().unwrap_or_default();
                match value.to_i128().and_then(|v| i32::try_from(v).ok()) {
                    Some(v) => v as u32,
                    None => {
                        return Err(err(
                            "22003",
                            alloc::format!("value \"{text}\" is out of range for type integer"),
                        ));
                    }
                }
            }
            _ => return Err(self.fail()),
        };
        self.bump()?;
        Ok(level)
    }

    fn method(&mut self, m: MethodKw) -> Result<Item, JpError> {
        self.bump()?;
        let item = match m {
            MethodKw::Plain(m) => Item::Method(m),
            MethodKw::Datetime => match self.tok.tok.clone() {
                Tok::Str(s) => {
                    self.bump()?;
                    Item::Datetime(Some(s))
                }
                _ => Item::Datetime(None),
            },
            MethodKw::Timed(k) => match self.tok.tok.clone() {
                Tok::Num { value, int: true } => {
                    self.bump()?;
                    Item::Timed(k, Some(value))
                }
                _ => Item::Timed(k, None),
            },
            MethodKw::Decimal => return self.decimal_args(),
        };
        self.expect_op(")")?;
        Ok(item)
    }

    fn decimal_args(&mut self) -> Result<Item, JpError> {
        let mut args: Vec<BigNumeric> = Vec::new();
        if !self.is_op(")") {
            loop {
                let neg = self.is_op("-");
                if neg || self.is_op("+") {
                    self.bump()?;
                }
                let Tok::Num { value, int: true } = self.tok.tok.clone() else {
                    return Err(self.fail());
                };
                self.bump()?;
                args.push(if neg { value.neg() } else { value });
                if !self.is_op(",") {
                    break;
                }
                self.bump()?;
            }
        }
        self.expect_op(")")?;
        if args.len() > 2 {
            return Err(err(
                "42601",
                "invalid input syntax for type jsonpath DETAIL: .decimal() can only have an optional precision[,scale].",
            ));
        }
        let mut it = args.into_iter();
        Ok(Item::Decimal(it.next(), it.next()))
    }
}

#[derive(Clone, Copy)]
enum MethodKw {
    Plain(Method),
    Datetime,
    Decimal,
    Timed(TimeKind),
}

fn method_of(kw: Kw) -> Option<MethodKw> {
    use MethodKw::{Datetime, Decimal, Plain, Timed};
    Some(match kw {
        Kw::Type => Plain(Method::Type),
        Kw::Size => Plain(Method::Size),
        Kw::Abs => Plain(Method::Abs),
        Kw::Floor => Plain(Method::Floor),
        Kw::Ceiling => Plain(Method::Ceiling),
        Kw::Double => Plain(Method::Double),
        Kw::Keyvalue => Plain(Method::Keyvalue),
        Kw::Bigint => Plain(Method::Bigint),
        Kw::Boolean => Plain(Method::Boolean),
        Kw::Integer => Plain(Method::Integer),
        Kw::Number => Plain(Method::Number),
        Kw::String => Plain(Method::String),
        Kw::Date => Plain(Method::Date),
        Kw::Datetime => Datetime,
        Kw::Decimal => Decimal,
        Kw::Time => Timed(TimeKind::Time),
        Kw::TimeTz => Timed(TimeKind::TimeTz),
        Kw::Timestamp => Timed(TimeKind::Timestamp),
        Kw::TimestampTz => Timed(TimeKind::TimestampTz),
        _ => return None,
    })
}
