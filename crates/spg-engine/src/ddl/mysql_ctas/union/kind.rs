//! What a branch of a UNION gives a column, and the type MySQL holds two of
//! them in.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::mysql_column::MysqlLobSize;
use spg_storage::{ColumnSchema, DataType, MysqlIntWidth};

use crate::mysql_dec_type::Num;
use crate::mysql_int_type::Int;

/// How a string is held, the one of two that holds both last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Form {
    /// a number, a date or a member of an ENUM, as it prints
    Printed,
    /// CHAR or BINARY
    Fixed,
    Varying,
    /// TEXT or BLOB
    Lob,
}

#[derive(Clone)]
pub(super) struct Text {
    /// characters, or bytes of a binary string
    pub(super) width: u32,
    pub(super) form: Form,
    pub(super) binary: bool,
    /// the bytes a character takes as binary
    pub(super) per_char: u32,
    /// none for one that takes the other's, or the connection's
    pub(super) collation: Option<String>,
}

#[derive(Clone)]
pub(super) enum Kind {
    Null,
    Num(Num),
    Real,
    Double,
    Year,
    Date,
    Time(u8),
    Datetime(u8),
    Timestamp(u8),
    Json,
    /// An ENUM or a SET, its column, and the characters of its widest value.
    Members(Box<ColumnSchema>, u32),
    Text(Text),
}

/// The type all of `kinds` fit. A string is as wide as the widest of them,
/// not as a type only some of them make.
pub(super) fn together(kinds: Vec<Kind>) -> Option<Kind> {
    let merged = (kinds.iter().cloned().map(Some)).reduce(|a, b| merge(a?, b?))??;
    if !matches!(merged, Kind::Text(_)) {
        return Some(merged);
    }
    let texts = kinds.into_iter().filter(|k| !matches!(k, Kind::Null));
    let texts = texts.map(text).reduce(|a, b| both(a?, b?));
    texts.flatten().map(Kind::Text)
}

/// A regexp result is a VARCHAR or VARBINARY to 512 wide, then a TEXT or BLOB.
pub(super) fn varying(width: u32) -> Form {
    if width <= 512 {
        Form::Varying
    } else {
        Form::Lob
    }
}

pub(super) fn bytes(collation: &str) -> u32 {
    crate::mysql_decl::char_bytes(crate::mysql_decl::charset_of(collation))
}

pub(super) fn char_text(width: u32, form: Form, collation: &str) -> Text {
    Text {
        width,
        form,
        binary: false,
        per_char: bytes(collation),
        collation: Some(collation.into()),
    }
}

pub(super) fn binary_text(width: u32, form: Form) -> Text {
    Text {
        width,
        form,
        binary: true,
        per_char: 1,
        collation: None,
    }
}

fn printed(width: u32) -> Text {
    Text {
        width,
        form: Form::Printed,
        binary: false,
        per_char: 1,
        collation: None,
    }
}

/// What a column of the type of `c` is.
pub(super) fn of_column(c: &ColumnSchema) -> Option<Kind> {
    let chars = |m: &String| u32::try_from(m.chars().count()).unwrap_or(u32::MAX);
    if let Some(all) = &c.inline_enum_variants {
        let widest = all.iter().map(chars).max().unwrap_or(0);
        return Some(Kind::Members(Box::new(c.clone()), widest));
    }
    if let Some(all) = &c.inline_set_variants {
        let commas = u32::try_from(all.len().saturating_sub(1)).unwrap_or(0);
        let widest = all.iter().map(chars).sum::<u32>() + commas;
        return Some(Kind::Members(Box::new(c.clone()), widest));
    }
    let size = c.mysql.as_ref().and_then(|m| m.size);
    let limit = |size: MysqlLobSize| u32::try_from(size.limit()).unwrap_or(u32::MAX);
    let collation = || crate::system_catalog::mysql_collation_name(c);
    let fsp = c.mysql_fsp.unwrap_or(0);
    Some(match c.ty {
        DataType::SmallInt | DataType::Int | DataType::BigInt => {
            let width = c.mysql_int_width.unwrap_or(match c.ty {
                DataType::SmallInt => MysqlIntWidth::Small,
                DataType::Int => MysqlIntWidth::Int,
                _ => MysqlIntWidth::Big,
            });
            let int = Int::column(width, c.is_unsigned);
            Kind::Num(Num::Int(c.mysql_len.map_or(int, |len| int.with_len(len))))
        }
        DataType::Numeric { precision, scale } => {
            let scale = u16::try_from(scale).ok()?;
            Kind::Num(Num::column(
                c.mysql_int_width,
                Some((precision, scale)),
                c.is_unsigned,
            )?)
        }
        DataType::Real => Kind::Real,
        DataType::Float => Kind::Double,
        DataType::Year => Kind::Year,
        DataType::Date => Kind::Date,
        DataType::Time => Kind::Time(fsp),
        DataType::Timestamp | DataType::Timestamptz if c.mysql_declared_timestamp => {
            Kind::Timestamp(fsp)
        }
        DataType::Timestamp | DataType::Timestamptz => Kind::Datetime(fsp),
        DataType::Json | DataType::Jsonb => Kind::Json,
        DataType::Varchar(n) => Kind::Text(char_text(n, Form::Varying, collation())),
        DataType::Char(n) => Kind::Text(char_text(n, Form::Fixed, collation())),
        DataType::Text => Kind::Text(char_text(limit(size?), Form::Lob, collation())),
        DataType::Bytes => Kind::Text(match c.mysql_binary {
            Some(b) if b.fixed => binary_text(b.len, Form::Fixed),
            Some(b) => binary_text(b.len, Form::Varying),
            None => binary_text(limit(size?), Form::Lob),
        }),
        _ => return None,
    })
}

fn merge(a: Kind, b: Kind) -> Option<Kind> {
    use Kind::{Date, Datetime, Double, Json, Null, Real, Time, Timestamp, Year};
    let year = || Num::Int(Int::year());
    Some(match (a, b) {
        (Null, x) | (x, Null) => x,
        (Kind::Num(a), Kind::Num(b)) => Kind::Num(crate::mysql_dec_type::merge(a, b)),
        (Kind::Num(n), Year) | (Year, Kind::Num(n)) => {
            Kind::Num(crate::mysql_dec_type::merge(n, year()))
        }
        // a FLOAT holds an integer but an INT, and a BIGINT only after it
        (Real, Kind::Num(Num::Int(i))) if i.width() != Some(MysqlIntWidth::Int) => Real,
        (Kind::Num(Num::Int(i)), Real) if narrow(i) => Real,
        (Real, Real | Year) | (Year, Real) => Real,
        (Real | Double, Kind::Num(_) | Real | Double | Year)
        | (Kind::Num(_) | Year, Real | Double) => Double,
        (Year, Year) => Year,
        (Date, Date) => Date,
        (Time(a), Time(b)) => Time(a.max(b)),
        (Timestamp(a), Timestamp(b)) => Timestamp(a.max(b)),
        (Json, Json) => Json,
        (a, b) => match (moment(&a), moment(&b)) {
            (Some(a), Some(b)) => Datetime(a.max(b)),
            _ => Kind::Text(both(text(a)?, text(b)?)?),
        },
    })
}

const fn narrow(int: Int) -> bool {
    use MysqlIntWidth::{Medium, Small, Tiny};
    matches!(int.width(), Some(Tiny | Small | Medium))
}

/// A date's or a time's digits of a second.
const fn moment(kind: &Kind) -> Option<u8> {
    match kind {
        Kind::Date => Some(0),
        Kind::Time(f) | Kind::Datetime(f) | Kind::Timestamp(f) => Some(*f),
        _ => None,
    }
}

/// `kind` as the string MySQL reads it as beside one.
fn text(kind: Kind) -> Option<Text> {
    let seconds = |f: u8| if f > 0 { 1 + u32::from(f) } else { 0 };
    Some(match kind {
        Kind::Text(t) => t,
        Kind::Null => printed(0),
        Kind::Num(Num::Int(i)) => printed(i.len()),
        Kind::Num(Num::Dec {
            prec,
            scale,
            unsigned,
        }) => printed(prec + u32::from(scale > 0) + u32::from(!unsigned)),
        Kind::Real => printed(12),
        Kind::Double => printed(22),
        Kind::Year => printed(4),
        Kind::Date => printed(10),
        Kind::Time(f) => printed(10 + seconds(f)),
        Kind::Datetime(f) | Kind::Timestamp(f) => printed(19 + seconds(f)),
        Kind::Json => char_text(u32::MAX, Form::Lob, "utf8mb4_bin"),
        Kind::Members(c, width) => {
            let collation = crate::system_catalog::mysql_collation_name(&c);
            char_text(width, Form::Printed, collation)
        }
    })
}

fn both(a: Text, b: Text) -> Option<Text> {
    let form = a.form.max(b.form);
    if a.binary || b.binary {
        let width = |t: &Text| t.width.saturating_mul(t.per_char);
        return Some(binary_text(width(&a).max(width(&b)), form));
    }
    let collation = match (a.collation, b.collation) {
        (Some(a), Some(b)) => Some(stronger(a, b)?),
        (a, b) => a.or(b),
    };
    Some(Text {
        width: a.width.max(b.width),
        form,
        binary: false,
        per_char: (collation.as_deref()).map_or(a.per_char.max(b.per_char), bytes),
        collation,
    })
}

/// The collation two columns' strings share: that of the character set that
/// holds the other's, and a `_bin` one within a set.
fn stronger(a: String, b: String) -> Option<String> {
    let set = crate::mysql_decl::charset_of;
    if a == b {
        return Some(a);
    }
    let holds = |x: &str| {
        ["ascii", "latin1", "utf8mb4"]
            .iter()
            .position(|s| *s == set(x))
    };
    let over = |x: &str, y: &str| {
        if set(x) == set(y) {
            x.ends_with("_bin")
        } else {
            holds(x) > holds(y) && holds(y).is_some()
        }
    };
    match (over(&a, &b), over(&b, &a)) {
        (true, false) => Some(a),
        (false, true) => Some(b),
        _ => None,
    }
}
