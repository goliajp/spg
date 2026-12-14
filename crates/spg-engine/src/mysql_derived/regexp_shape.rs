//! The result MySQL 9.7.4 gives `regexp_substr` and `regexp_replace`: a
//! character string, a binary string or error 3995, and how wide, decided by
//! the kind of each string operand alone. A character column, a string
//! literal, an integer column and NULL beside a fixed-length binary column
//! (BINARY, TINYBLOB, BLOB, MEDIUMBLOB) make a binary string, where any
//! other binary string beside a character string or literal is 3995; two
//! NULLs make a binary string too. An operand of a kind not measured, a
//! connection not of utf8mb4, and an older release's log make no answer.

use spg_sql::ast::{CastTarget, ColumnName, Expr, Literal, SelectStatement};
use spg_sql::mysql_column::MysqlLobSize;
use spg_storage::{ColumnSchema, DataType, MysqlIntWidth};

/// What a call's operands are looked up in.
pub(crate) struct Ctx<'a> {
    /// The session's `collation_connection`.
    pub(crate) connection: &'a str,
    pub(crate) column: &'a dyn Fn(&ColumnName) -> Option<&'a ColumnSchema>,
}

pub(crate) enum Outcome<'a> {
    Char { collation: &'a str, chars: u32 },
    Binary { bytes: u32 },
    Mismatch { first: &'a str, other: &'a str },
}

pub(crate) struct Shape<'a> {
    pub(crate) outcome: Outcome<'a>,
    pub(crate) replace: bool,
    /// Whether no operand can be NULL; `None` when one is a function's result.
    pub(crate) not_null: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Char,
    Literal,
    Number,
    Null,
    Fixed,
    Binary,
}

#[derive(Clone, Copy)]
struct Operand<'a> {
    kind: Kind,
    /// characters, or bytes of a binary string
    width: u32,
    /// a character string's collation
    collation: &'a str,
    not_null: Option<bool>,
    from: From,
}

/// Where an operand comes from: only a written column or literal was
/// measured as a replacement.
#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    Column,
    Literal,
    Call,
}

const LATIN1: &str = "latin1_swedish_ci";
/// What REGEXP_REPLACE's result holds, in characters or bytes.
const REPLACED: u32 = 16_777_216;

/// The shape of `name(args)`; `None` for any other function, an older
/// release's log, a connection other than utf8mb4, or an operand not classed.
pub(crate) fn shape<'a>(name: &str, args: &'a [Expr], cx: &Ctx<'a>) -> Option<Shape<'a>> {
    if crate::replay_mode::older_release() || charset(cx.connection) != "utf8mb4" {
        return None;
    }
    let replace = if name.eq_ignore_ascii_case("regexp_substr") {
        if !(2..=5).contains(&args.len()) {
            return None;
        }
        false
    } else if name.eq_ignore_ascii_case("regexp_replace") {
        if !(3..=6).contains(&args.len()) {
            return None;
        }
        true
    } else {
        return None;
    };
    let s = operand(&args[0], cx, false)?;
    let p = operand(&args[1], cx, false)?;
    if !matches!(
        p.kind,
        Kind::Literal | Kind::Null | Kind::Fixed | Kind::Binary
    ) {
        return None;
    }
    let mut outcome = combine(&s, &p, cx.connection);
    let mut not_null = s.not_null.zip(p.not_null).map(|(a, b)| a && b);
    if replace {
        let r = operand(&args[2], cx, false)?;
        outcome = replaced(outcome, &s, &p, &r, cx.connection)?;
        not_null = not_null.zip(r.not_null).map(|(a, b)| a && b);
    }
    Some(Shape {
        outcome,
        replace,
        not_null,
    })
}

impl Shape<'_> {
    /// The PostgreSQL type the result is held as.
    pub(crate) fn pg_type(&self) -> Option<DataType> {
        match self.outcome {
            Outcome::Char { .. } => Some(DataType::Text),
            Outcome::Binary { .. } => Some(DataType::Bytes),
            Outcome::Mismatch { .. } => None,
        }
    }
}

/// The width an integer column is read as a string with: an INT 11, an INT
/// UNSIGNED 10, a BIGINT 20; `None` for a ZEROFILL column and any other.
pub(crate) fn number_width(col: &ColumnSchema) -> Option<u32> {
    if col.mysql.as_ref().is_some_and(|m| m.zerofill.is_some()) {
        return None;
    }
    match (col.ty, col.is_unsigned, col.mysql_int_width) {
        (DataType::Int, false, None) => Some(11),
        (DataType::BigInt, true, Some(MysqlIntWidth::Int)) => Some(10),
        (DataType::BigInt, false, None) => Some(20),
        _ => None,
    }
}

fn combine<'a>(s: &Operand<'a>, p: &Operand<'a>, connection: &'a str) -> Outcome<'a> {
    let binary = |o: &Operand<'_>| matches!(o.kind, Kind::Fixed | Kind::Binary);
    if !binary(s) && !binary(p) {
        if s.kind == Kind::Null && p.kind == Kind::Null {
            return Outcome::Binary { bytes: 0 };
        }
        let collation = match (s.kind, p.kind) {
            (Kind::Char, _) => s.collation,
            (Kind::Number, Kind::Null) => LATIN1,
            _ => connection,
        };
        return Outcome::Char {
            collation,
            chars: char_width(s.width, collation),
        };
    }
    let fixed = s.kind == Kind::Fixed || p.kind == Kind::Fixed;
    let other = if s.kind == Kind::Binary { p } else { s };
    if !fixed && matches!(other.kind, Kind::Char | Kind::Literal) {
        return Outcome::Mismatch {
            first: name_of(s, connection),
            other: name_of(p, connection),
        };
    }
    Outcome::Binary { bytes: bytes_of(s) }
}

/// The outcome once regexp_replace's replacement `r` is beside it.
fn replaced<'a>(
    outcome: Outcome<'a>,
    s: &Operand<'a>,
    p: &Operand<'a>,
    r: &Operand<'a>,
    connection: &'a str,
) -> Option<Outcome<'a>> {
    let literal_or_binary = |o: &Operand<'_>| matches!(o.kind, Kind::Literal | Kind::Binary);
    let first = match outcome {
        Outcome::Mismatch { .. } => return Some(outcome),
        Outcome::Char { collation, .. } => collation,
        Outcome::Binary { .. } => "binary",
    };
    let mismatch = match (r.kind, &outcome) {
        (Kind::Fixed | Kind::Null, _) => false,
        (Kind::Literal | Kind::Char, Outcome::Binary { .. }) if r.from != From::Call => {
            literal_or_binary(s) || literal_or_binary(p)
        }
        (Kind::Literal | Kind::Char, _) if r.from != From::Call => false,
        (Kind::Binary, _) if r.from == From::Literal => {
            s.kind == Kind::Char
                || (matches!(outcome, Outcome::Char { .. })
                    && !(s.kind == Kind::Number && p.kind == Kind::Null))
        }
        _ => return None,
    };
    if mismatch {
        return Some(Outcome::Mismatch {
            first,
            other: name_of(r, connection),
        });
    }
    Some(match outcome {
        Outcome::Char { collation, .. } => Outcome::Char {
            collation,
            chars: REPLACED,
        },
        _ => Outcome::Binary { bytes: REPLACED },
    })
}

fn name_of<'a>(o: &Operand<'a>, connection: &'a str) -> &'a str {
    match o.kind {
        Kind::Fixed | Kind::Binary => "binary",
        Kind::Literal => connection,
        _ => o.collation,
    }
}

/// A binary result's bytes, from its subject.
fn bytes_of(s: &Operand<'_>) -> u32 {
    if s.kind == Kind::Literal {
        s.width.saturating_mul(4)
    } else {
        s.width
    }
}

/// A character result's characters: the subject's, or its bytes when those
/// are more than 65535.
fn char_width(chars: u32, collation: &str) -> u32 {
    let bytes = chars.saturating_mul(per_char(collation));
    if bytes <= 65_535 { chars } else { bytes }
}

fn charset(collation: &str) -> &'static str {
    crate::mysql_decl::charset_of(collation)
}

fn per_char(collation: &str) -> u32 {
    if charset(collation) == "latin1" { 1 } else { 4 }
}

fn operand<'a>(e: &'a Expr, cx: &Ctx<'a>, nested: bool) -> Option<Operand<'a>> {
    let leaf = |kind, width, collation, not_null| Operand {
        kind,
        width,
        collation,
        not_null: Some(not_null),
        from: From::Literal,
    };
    match e {
        Expr::Literal(Literal::Null) if !nested => Some(leaf(Kind::Null, 0, "", false)),
        Expr::Literal(Literal::String(s)) => Some(leaf(
            Kind::Literal,
            u32::try_from(s.chars().count()).ok()?,
            cx.connection,
            true,
        )),
        Expr::Column(c) => column(c, cx, nested),
        _ if nested => None,
        _ => {
            let bytes = hex_literal(e).map(|b| leaf(Kind::Binary, b, "", true));
            bytes.or_else(|| made(e, cx))
        }
    }
}

/// `X'..'`, `0x..` or `b'..'`: a cast of `\x..` to bytea, as the MySQL
/// parser writes it and as a view's stored body reads back.
fn hex_literal(e: &Expr) -> Option<u32> {
    let Expr::Cast { expr, target } = e else {
        return None;
    };
    let bytea = match target {
        CastTarget::Bytea => true,
        CastTarget::Named(n) => n == "bytea",
        _ => false,
    };
    match &**expr {
        Expr::Literal(Literal::String(s)) if bytea && s.starts_with("\\x") => {
            u32::try_from((s.len() - 2) / 2).ok()
        }
        _ => None,
    }
}

fn column<'a>(c: &ColumnName, cx: &Ctx<'a>, nested: bool) -> Option<Operand<'a>> {
    let col = (cx.column)(c)?;
    let of = |kind, width, collation| {
        Some(Operand {
            kind,
            width,
            collation,
            not_null: Some(!col.nullable),
            from: From::Column,
        })
    };
    if let Some(width) = number_width(col) {
        return of(Kind::Number, width, "");
    }
    if let Some(b) = col.mysql_binary {
        let kind = if b.fixed { Kind::Fixed } else { Kind::Binary };
        return if nested { None } else { of(kind, b.len, "") };
    }
    let size = col.mysql.as_ref().and_then(|m| m.size);
    if col.ty == DataType::Bytes {
        let width = match size? {
            MysqlLobSize::Long => return None,
            s => u32::try_from(s.limit()).ok()?,
        };
        return if nested {
            None
        } else {
            of(Kind::Fixed, width, "")
        };
    }
    let collation = crate::system_catalog::mysql_collation_name(col);
    let set = charset(collation);
    if set != "utf8mb4" && (nested || set != "latin1") {
        return None;
    }
    let width = match col.ty {
        DataType::Varchar(n) | DataType::Char(n) => n,
        DataType::Text if col.mysql.as_ref()?.lob_len.is_none() => match size? {
            MysqlLobSize::Long => {
                u32::try_from(size?.limit() / u64::from(per_char(collation))).ok()?
            }
            s => u32::try_from(s.limit()).ok()?,
        },
        _ => return None,
    };
    of(Kind::Char, width, collation)
}

/// The kind of a function's result, for the functions measured.
fn made<'a>(e: &'a Expr, cx: &Ctx<'a>) -> Option<Operand<'a>> {
    let (kind, width, collation) = match e {
        Expr::Cast {
            expr,
            target: CastTarget::Named(n),
        } if n == "binary" => (Kind::Binary, written(expr, cx)?.saturating_mul(4), ""),
        Expr::FunctionCall { name, args, .. } => match name.to_ascii_lowercase().as_str() {
            "concat" => concat(args, cx)?,
            "lower" | "upper" => match args.as_slice() {
                [a @ Expr::Column(_)] => {
                    let o = operand(a, cx, true).filter(|o| o.kind == Kind::Char)?;
                    (Kind::Char, o.width, o.collation)
                }
                _ => return None,
            },
            "unhex" => match args.as_slice() {
                [a] => (Kind::Binary, written(a, cx)?.saturating_mul(2), ""),
                _ => return None,
            },
            "regexp_substr" | "regexp_replace" => match shape(name, args, cx)?.outcome {
                Outcome::Char { collation, chars } => (Kind::Char, chars, collation),
                Outcome::Binary { bytes } => (Kind::Binary, bytes, ""),
                Outcome::Mismatch { .. } => return None,
            },
            _ => return None,
        },
        _ => return None,
    };
    Some(Operand {
        kind,
        width,
        collation,
        not_null: None,
        from: From::Call,
    })
}

/// The characters of a string literal or a utf8mb4 character column.
fn written<'a>(e: &'a Expr, cx: &Ctx<'a>) -> Option<u32> {
    let o = operand(e, cx, true)?;
    matches!(o.kind, Kind::Literal | Kind::Char).then_some(o.width)
}

/// CONCAT of utf8mb4 character columns, integer columns and literals, a
/// column among them, is a character string as wide as its parts; of
/// VARBINARY columns and literals a binary string, a literal four bytes a
/// character.
fn concat<'a>(args: &'a [Expr], cx: &Ctx<'a>) -> Option<(Kind, u32, &'a str)> {
    let parts: Option<alloc::vec::Vec<Operand<'a>>> = args
        .iter()
        .map(|a| match a {
            Expr::Column(c) => match (cx.column)(c)?.mysql_binary {
                Some(b) if !b.fixed => Some(Operand {
                    kind: Kind::Binary,
                    width: b.len,
                    collation: "",
                    not_null: None,
                    from: From::Column,
                }),
                _ => operand(a, cx, true),
            },
            _ => operand(a, cx, true),
        })
        .collect();
    let parts = parts?;
    if parts.len() < 2 {
        return None;
    }
    let has = |k: Kind| parts.iter().any(|o| o.kind == k);
    let sum =
        |f: &dyn Fn(&Operand<'_>) -> u32| parts.iter().fold(0u32, |n, o| n.saturating_add(f(o)));
    if has(Kind::Binary) {
        if parts
            .iter()
            .any(|o| !matches!(o.kind, Kind::Binary | Kind::Literal))
        {
            return None;
        }
        let width = sum(&|o| {
            if o.kind == Kind::Literal {
                o.width.saturating_mul(4)
            } else {
                o.width
            }
        });
        return Some((Kind::Binary, width, ""));
    }
    if !has(Kind::Char) && !has(Kind::Number) {
        return None;
    }
    let collation = (parts.iter())
        .find(|o| o.kind == Kind::Char)
        .map_or(cx.connection, |o| o.collation);
    Some((Kind::Char, sum(&|o| o.width), collation))
}

/// A result column's MySQL definition: its type code, length, and whether
/// it is a binary string that cannot be NULL.
pub(crate) struct Wire {
    pub(crate) code: u8,
    pub(crate) length: u32,
    pub(crate) binary: bool,
    pub(crate) not_null: bool,
}

impl Shape<'_> {
    /// The column definition MySQL sends; `None` where it is not known.
    pub(crate) fn wire(&self) -> Option<Wire> {
        let (length, bytes, binary) = match self.outcome {
            Outcome::Char { collation, chars } => (
                chars.saturating_mul(4),
                chars.saturating_mul(per_char(collation)),
                false,
            ),
            Outcome::Binary { bytes } => (bytes, bytes, true),
            Outcome::Mismatch { .. } => return None,
        };
        let not_null = match (binary && self.replace, self.not_null) {
            (false, _) => false,
            (true, known) => known?,
        };
        Some(Wire {
            code: type_code(bytes),
            length,
            binary,
            not_null,
        })
    }
}

/// VAR_STRING, MEDIUM_BLOB or LONG_BLOB, by the bytes a value can hold.
const fn type_code(bytes: u32) -> u8 {
    match bytes {
        0..=65_535 => 0xfd,
        65_536..=16_777_215 => 0xfa,
        _ => 0xfb,
    }
}

/// The shape of `name(args)` in `s`'s list, each column read as the stored
/// table's column it comes from; a view's or a computed column has none.
pub(crate) fn of_item<T>(
    name: &str,
    args: &[Expr],
    s: &SelectStatement,
    cx: &crate::mysql_origins::Ctx<'_>,
    then: impl FnOnce(&Shape<'_>) -> Option<T>,
) -> Option<T> {
    let items = crate::mysql_origins::from_items(s);
    let column = |c: &ColumnName| {
        let o = crate::mysql_origins::column(c, &items, cx, 0)?;
        let qualified = alloc::format!("{}.{}", o.db, o.org_table);
        let table = (cx.cat.get(&qualified)).or_else(|| cx.cat.get(&o.org_table))?;
        (table.schema().columns.iter()).find(|col| col.name.eq_ignore_ascii_case(&o.org_name))
    };
    let shaped = Ctx {
        connection: cx.connection,
        column: &column,
    };
    then(&shape(name, args, &shaped)?)
}

#[cfg(test)]
mod tests;
