//! Syntax tree of a jsonpath and its canonical text form (the output of
//! the `jsonpath` type, matching PG18 byte for byte).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::bignum::BigNumeric;

#[derive(Debug, Clone)]
pub(crate) struct JsonPath {
    pub strict: bool,
    pub root: Node,
}

/// one item of a path chain; `next` is the accessor applied to its result
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub item: Item,
    pub next: Option<Box<Node>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    And,
    Or,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    StartsWith,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Type,
    Size,
    Abs,
    Floor,
    Ceiling,
    Double,
    Keyvalue,
    Bigint,
    Boolean,
    Integer,
    Number,
    String,
    Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimeKind {
    Time,
    TimeTz,
    Timestamp,
    TimestampTz,
}

pub(crate) const RE_ICASE: u8 = 1;
pub(crate) const RE_DOTALL: u8 = 2;
pub(crate) const RE_MLINE: u8 = 4;
pub(crate) const RE_QUOTE: u8 = 16;

#[derive(Debug, Clone)]
pub(crate) enum Item {
    Null,
    Bool(bool),
    Num(BigNumeric),
    Str(String),
    Root,
    Current,
    Last,
    Var(String),
    Binary(Op, Box<Node>, Box<Node>),
    /// `true` for unary minus
    Unary(bool, Box<Node>),
    Not(Box<Node>),
    IsUnknown(Box<Node>),
    Exists(Box<Node>),
    LikeRegex {
        expr: Box<Node>,
        pattern: String,
        flags: u8,
    },
    Key(String),
    AnyKey,
    AnyArray,
    Index(Vec<(Node, Option<Node>)>),
    /// `.**{first to last}`; `u32::MAX` stands for `last`
    Any {
        first: u32,
        last: u32,
    },
    Filter(Box<Node>),
    Method(Method),
    Datetime(Option<String>),
    Decimal(Option<BigNumeric>, Option<BigNumeric>),
    Timed(TimeKind, Option<BigNumeric>),
}

impl Node {
    pub(crate) fn leaf(item: Item) -> Self {
        Self { item, next: None }
    }

    /// append `tail` at the end of this chain
    pub(crate) fn push(&mut self, tail: Node) {
        match &mut self.next {
            Some(n) => n.push(tail),
            None => self.next = Some(Box::new(tail)),
        }
    }
}

impl Op {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::And => "&&",
            Self::Or => "||",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Gt => ">",
            Self::Le => "<=",
            Self::Ge => ">=",
            Self::StartsWith => "starts with",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Mod => "%",
        }
    }
}

impl Method {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::Size => "size",
            Self::Abs => "abs",
            Self::Floor => "floor",
            Self::Ceiling => "ceiling",
            Self::Double => "double",
            Self::Keyvalue => "keyvalue",
            Self::Bigint => "bigint",
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::String => "string",
            Self::Date => "date",
        }
    }
}

impl TimeKind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::TimeTz => "time_tz",
            Self::Timestamp => "timestamp",
            Self::TimestampTz => "timestamp_tz",
        }
    }
}

fn priority(item: &Item) -> u8 {
    match item {
        Item::Binary(Op::Or, ..) => 0,
        Item::Binary(Op::And, ..) => 1,
        Item::Binary(Op::Add | Op::Sub, ..) => 3,
        Item::Binary(Op::Mul | Op::Div | Op::Mod, ..) => 4,
        Item::Binary(..) => 2,
        Item::Unary(..) => 5,
        _ => 6,
    }
}

/// JSON string literal escaping as PG's `escape_json` does it
pub(crate) fn escape_json(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&alloc::format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

impl JsonPath {
    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        if self.strict {
            out.push_str("strict ");
        }
        print(&self.root, &mut out, false, true);
        out
    }
}

fn print_child(n: &Node, parent: &Item, out: &mut String) {
    print(n, out, false, priority(&n.item) <= priority(parent));
}

fn print(n: &Node, out: &mut String, in_key: bool, brackets: bool) {
    match &n.item {
        Item::Binary(op, l, r) => {
            if brackets {
                out.push('(');
            }
            print_child(l, &n.item, out);
            out.push(' ');
            out.push_str(op.name());
            out.push(' ');
            print_child(r, &n.item, out);
            if brackets {
                out.push(')');
            }
        }
        Item::LikeRegex {
            expr,
            pattern,
            flags,
        } => {
            if brackets {
                out.push('(');
            }
            print_child(expr, &n.item, out);
            out.push_str(" like_regex ");
            escape_json(pattern, out);
            if *flags != 0 {
                out.push_str(" flag \"");
                for (bit, c) in [
                    (RE_ICASE, 'i'),
                    (RE_DOTALL, 's'),
                    (RE_MLINE, 'm'),
                    (RE_QUOTE, 'q'),
                ] {
                    if flags & bit != 0 {
                        out.push(c);
                    }
                }
                out.push('"');
            }
            if brackets {
                out.push(')');
            }
        }
        Item::Unary(minus, a) => {
            if brackets {
                out.push('(');
            }
            out.push(if *minus { '-' } else { '+' });
            print_child(a, &n.item, out);
            if brackets {
                out.push(')');
            }
        }
        Item::Not(a) => {
            out.push_str("!(");
            print(a, out, false, false);
            out.push(')');
        }
        Item::IsUnknown(a) => {
            out.push('(');
            print(a, out, false, false);
            out.push_str(") is unknown");
        }
        Item::Exists(a) => {
            out.push_str("exists (");
            print(a, out, false, false);
            out.push(')');
        }
        Item::Num(v) => {
            if n.next.is_some() {
                out.push('(');
            }
            out.push_str(&v.to_decimal_str());
            if n.next.is_some() {
                out.push(')');
            }
        }
        Item::Index(list) => {
            out.push('[');
            for (i, (from, to)) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                print(from, out, false, false);
                if let Some(to) = to {
                    out.push_str(" to ");
                    print(to, out, false, false);
                }
            }
            out.push(']');
        }
        Item::Filter(p) => {
            out.push_str("?(");
            print(p, out, false, false);
            out.push(')');
        }
        other => print_simple(other, out, in_key),
    }
    if let Some(next) = &n.next {
        print(next, out, true, true);
    }
}

fn print_simple(item: &Item, out: &mut String, in_key: bool) {
    match item {
        Item::Null => out.push_str("null"),
        Item::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Item::Str(s) => escape_json(s, out),
        Item::Root => out.push('$'),
        Item::Current => out.push('@'),
        Item::Last => out.push_str("last"),
        Item::Var(name) => {
            out.push('$');
            escape_json(name, out);
        }
        Item::Key(k) => {
            if in_key {
                out.push('.');
            }
            escape_json(k, out);
        }
        Item::AnyKey => {
            if in_key {
                out.push('.');
            }
            out.push('*');
        }
        Item::AnyArray => out.push_str("[*]"),
        Item::Any { first, last } => {
            if in_key {
                out.push('.');
            }
            out.push_str("**");
            let lv = |v: u32| {
                if v == u32::MAX {
                    String::from("last")
                } else {
                    alloc::format!("{v}")
                }
            };
            if !(*first == 0 && *last == u32::MAX) {
                if first == last {
                    out.push_str(&alloc::format!("{{{}}}", lv(*first)));
                } else {
                    out.push_str(&alloc::format!("{{{} to {}}}", lv(*first), lv(*last)));
                }
            }
        }
        Item::Method(m) => {
            out.push('.');
            out.push_str(m.name());
            out.push_str("()");
        }
        Item::Datetime(t) => {
            out.push_str(".datetime(");
            if let Some(t) = t {
                escape_json(t, out);
            }
            out.push(')');
        }
        Item::Decimal(p, s) => {
            out.push_str(".decimal(");
            if let Some(p) = p {
                out.push_str(&p.to_decimal_str());
            }
            if let Some(s) = s {
                out.push(',');
                out.push_str(&s.to_decimal_str());
            }
            out.push(')');
        }
        Item::Timed(k, p) => {
            out.push('.');
            out.push_str(k.name());
            out.push('(');
            if let Some(p) = p {
                out.push_str(&p.to_decimal_str());
            }
            out.push(')');
        }
        _ => unreachable!("compound items print in `print`"),
    }
}
