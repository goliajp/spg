//! One column's bytes as MySQL's CHECKSUM TABLE feeds them to its CRC-32:
//! the value as its row buffer holds it, a string without its length.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, MysqlIntWidth, Value};

use crate::mysql_decl::{char_bytes, charset_of};
use crate::system_catalog::{mysql_collation_name, mysql_is_character_type};

/// The decimal digits of a group and the bytes they take.
const GROUP: usize = 9;
const GROUP_BYTES: [usize; 10] = [0, 1, 1, 2, 2, 3, 3, 4, 4, 4];
const SECOND: i64 = 1_000_000;
/// The first second past the last a TIMESTAMP holds.
const TIMESTAMP_END: i64 = 1 << 31;

/// Whether the column is one MySQL keeps at the length of its value.
pub(super) fn is_variable(col: &ColumnSchema) -> bool {
    if col.inline_enum_variants.is_some() || col.inline_set_variants.is_some() {
        return false;
    }
    match col.ty {
        DataType::Varchar(_)
        | DataType::Text
        | DataType::Json
        | DataType::Jsonb
        | DataType::Vector { .. } => true,
        DataType::Bytes => !col.mysql_binary.is_some_and(|b| b.fixed),
        _ => false,
    }
}

/// `v` in column `col`, appended to `out`; `None` for a type, a value or a
/// character set these bytes are not known for.
pub(super) fn value(col: &ColumnSchema, v: &Value<'_>, out: &mut Vec<u8>) -> Option<()> {
    if let Some(all) = &col.inline_enum_variants {
        let at = all.iter().position(|m| Some(m.as_str()) == text(v));
        // the empty string a refused value leaves has number 0
        let n = at.map_or_else(|| text(v)?.is_empty().then_some(0), |i| Some(i + 1))?;
        out.extend_from_slice(&n.to_le_bytes()[..if all.len() > 255 { 2 } else { 1 }]);
        return Some(());
    }
    if let Some(all) = &col.inline_set_variants {
        return set(all, text(v)?, out);
    }
    if let Some(width) = int_width(col) {
        out.extend_from_slice(&integer(v)?.to_le_bytes()[..width]);
        return Some(());
    }
    match (col.ty, v) {
        (DataType::Real, Value::Real(x)) => out.extend_from_slice(&x.to_le_bytes()),
        (DataType::Float, Value::Float(x)) => out.extend_from_slice(&x.to_le_bytes()),
        (DataType::Numeric { precision, scale }, _) if precision > 0 => {
            decimal(&crate::eval::value_to_text(v), precision, scale, out)?;
        }
        (DataType::Date, Value::Date(days)) => {
            let (y, m, d) = civil(i64::from(*days))?;
            let packed = y * 512 + m * 32 + d;
            out.extend_from_slice(&packed.to_le_bytes()[..3]);
        }
        (
            DataType::Timestamp | DataType::Timestamptz,
            Value::Timestamp(us) | Value::Timestamptz(us),
        ) => {
            let seconds = us.div_euclid(SECOND);
            if !col.mysql_declared_timestamp {
                datetime(seconds, out)?;
            } else if (1..TIMESTAMP_END).contains(&seconds) {
                big_endian(seconds, 4, out);
            } else {
                return None;
            }
            let part = us.rem_euclid(SECOND);
            fraction(part, digits(col, part), out);
        }
        // the bytes a NOT NULL column without a value holds too
        (DataType::Date, Value::ZeroDate)
        | (DataType::Timestamp | DataType::Timestamptz, Value::ZeroTimestamp) => zero(col, out)?,
        (DataType::Time, Value::Time(us)) => time(*us, digits(col, *us % SECOND), out),
        (DataType::Year, Value::Year(y)) => {
            out.push(u8::try_from(y.saturating_sub(1900)).ok()?);
        }
        (DataType::Bit(_), Value::BitString { nbits, bytes }) => bits(*nbits, bytes, out),
        (DataType::Vector { .. }, Value::Vector(all)) => {
            out.extend(all.iter().flat_map(|x| x.to_le_bytes()));
        }
        (DataType::Json | DataType::Jsonb, Value::Json(t)) => {
            out.extend_from_slice(super::json::text(t)?.as_bytes());
        }
        (DataType::Bytes, Value::Bytes(b)) => {
            padded(b, col.mysql_binary.filter(|b| b.fixed).map(|b| b.len), out)
        }
        _ if mysql_is_character_type(col) => string(col, text(v)?, out)?,
        _ => return None,
    }
    Some(())
}

/// What a column without a value holds when it has no constant DEFAULT.
pub(super) fn zero(col: &ColumnSchema, out: &mut Vec<u8>) -> Option<()> {
    let zeros = |n: usize, out: &mut Vec<u8>| out.resize(out.len() + n, 0);
    if let Some(all) = &col.inline_enum_variants {
        zeros(if all.len() > 255 { 2 } else { 1 }, out);
        return Some(());
    }
    if let Some(all) = &col.inline_set_variants {
        return set(all, "", out);
    }
    if let Some(width) = int_width(col) {
        zeros(width, out);
        return Some(());
    }
    match col.ty {
        DataType::Real => zeros(4, out),
        DataType::Float => zeros(8, out),
        DataType::Numeric { precision, scale } if precision > 0 => {
            decimal("0", precision, scale, out)?;
        }
        DataType::Date => zeros(3, out),
        DataType::Timestamp | DataType::Timestamptz => {
            if col.mysql_declared_timestamp {
                zeros(4, out);
            } else {
                big_endian(DATETIME_ZERO, 5, out);
            }
            fraction(0, digits(col, 0), out);
        }
        DataType::Time => time(0, digits(col, 0), out),
        DataType::Year => zeros(1, out),
        DataType::Bit(n) => zeros(n.div_ceil(8) as usize, out),
        DataType::Vector { .. } => {}
        DataType::Json | DataType::Jsonb => out.extend_from_slice(b"null"),
        DataType::Bytes => padded(
            &[],
            col.mysql_binary.filter(|b| b.fixed).map(|b| b.len),
            out,
        ),
        _ if mysql_is_character_type(col) => string(col, "", out)?,
        _ => return None,
    }
    Some(())
}

fn text<'a>(v: &'a Value<'_>) -> Option<&'a str> {
    match v {
        Value::Text(t) | Value::BpChar(t) => Some(t),
        _ => None,
    }
}

fn int_width(col: &ColumnSchema) -> Option<usize> {
    Some(match (col.mysql_int_width, col.ty) {
        (Some(MysqlIntWidth::Tiny), _) | (None, DataType::Bool) => 1,
        (Some(MysqlIntWidth::Small), _) | (None, DataType::SmallInt) => 2,
        (Some(MysqlIntWidth::Medium), _) => 3,
        (Some(MysqlIntWidth::Int), _) | (None, DataType::Int) => 4,
        (Some(MysqlIntWidth::Big), _) | (None, DataType::BigInt) => 8,
        _ => return None,
    })
}

fn integer(v: &Value<'_>) -> Option<i128> {
    Some(match v {
        Value::Bool(b) => i128::from(*b),
        Value::SmallInt(n) => i128::from(*n),
        Value::Int(n) => i128::from(*n),
        Value::BigInt(n) => i128::from(*n),
        // BIGINT UNSIGNED
        Value::Numeric {
            scaled, scale: 0, ..
        } => *scaled,
        _ => return None,
    })
}

/// The members as a bit mask, in 1, 2, 3, 4 or 8 bytes.
fn set(all: &[String], chosen: &str, out: &mut Vec<u8>) -> Option<()> {
    let mut mask = 0u64;
    for member in chosen.split(',').filter(|m| !m.is_empty()) {
        mask |= 1 << all.iter().position(|m| m == member)?;
    }
    let width = match all.len().div_ceil(8) {
        n @ 0..=4 => n,
        _ => 8,
    };
    out.extend_from_slice(&mask.to_le_bytes()[..width]);
    Some(())
}

/// The low `width` bytes of `n`, the highest first.
fn big_endian(n: i64, width: usize, out: &mut Vec<u8>) {
    out.extend_from_slice(&n.to_be_bytes()[8 - width..]);
}

/// Nine digits in four bytes, the group next to each end in fewer; the
/// sign bit is the first one turned over, a negative number all of them.
fn decimal(text: &str, precision: u16, scale: i16, out: &mut Vec<u8>) -> Option<()> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    if !whole
        .bytes()
        .chain(part.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let places = usize::try_from(scale).ok()?;
    let width = usize::from(precision).checked_sub(places)?;
    let whole = alloc::format!("{:0>width$}", whole.trim_start_matches('0'));
    let part = alloc::format!("{part:0<places$}");
    let start = out.len();
    let mut group = |digits: &str| -> Option<()> {
        let n: u32 = if digits.is_empty() {
            0
        } else {
            digits.parse().ok()?
        };
        out.extend_from_slice(&n.to_be_bytes()[4 - GROUP_BYTES[digits.len()]..]);
        Some(())
    };
    let (head, rest) = whole.split_at(whole.len() % GROUP);
    group(head)?;
    for at in (0..rest.len()).step_by(GROUP) {
        group(&rest[at..at + GROUP])?;
    }
    for at in (0..part.len()).step_by(GROUP) {
        group(&part[at..part.len().min(at + GROUP)])?;
    }
    if negative {
        out[start..].iter_mut().for_each(|b| *b = !*b);
    }
    *out.get_mut(start)? ^= 0x80;
    Some(())
}

const DATETIME_ZERO: i64 = 0x80_0000_0000;

/// The digits of a second a value with `part` microseconds is read with: a
/// column that declares none is MySQL's `DATETIME` for a whole second, and
/// for a fraction, which a `DATETIME` has no room for, its `DATETIME(6)`.
fn digits(col: &ColumnSchema, part: i64) -> u8 {
    let declared = col.mysql_fsp.or(col.time_precision);
    declared.unwrap_or(if part == 0 { 0 } else { 6 })
}

/// Year, month and day, for a year MySQL's dates have.
fn civil(days: i64) -> Option<(u32, u32, u32)> {
    let (y, m, d) = crate::eval::civil_from_days(i32::try_from(days).ok()?);
    let y = u32::try_from(y).ok().filter(|y| *y <= 9999)?;
    Some((y, m, d))
}

fn datetime(seconds: i64, out: &mut Vec<u8>) -> Option<()> {
    let (y, m, d) = civil(seconds.div_euclid(86_400))?;
    let day = (i64::from(y) * 13 + i64::from(m)) << 5 | i64::from(d);
    let packed = day << 17 | clock(seconds.rem_euclid(86_400));
    big_endian(packed + DATETIME_ZERO, 5, out);
    Some(())
}

/// Hours, minutes and seconds, six bits each for the last two.
const fn clock(seconds: i64) -> i64 {
    (seconds / 3600) << 12 | (seconds / 60 % 60) << 6 | (seconds % 60)
}

/// A fraction of a second takes a byte for every two digits declared.
fn fraction(us: i64, fsp: u8, out: &mut Vec<u8>) {
    let bytes = u32::from(fsp.div_ceil(2));
    big_endian(us / 10i64.pow(6 - 2 * bytes), bytes as usize, out);
}

fn time(us: i64, fsp: u8, out: &mut Vec<u8>) {
    let bytes = u32::from(fsp.div_ceil(2));
    let size = us.abs();
    let packed = (clock(size / SECOND) << (8 * bytes)) | (size % SECOND / 10i64.pow(6 - 2 * bytes));
    let signed = if us < 0 { -packed } else { packed };
    big_endian(signed + (0x80_0000 << (8 * bytes)), 3 + bytes as usize, out);
}

/// The bits, the last one in the last byte's lowest place.
fn bits(nbits: u32, bytes: &[u8], out: &mut Vec<u8>) {
    let shift = (8 - nbits % 8) % 8;
    let mut carried = 0u16;
    for b in bytes {
        carried = carried << 8 | u16::from(*b);
        out.push((carried >> shift).to_le_bytes()[0]);
    }
}

fn padded(bytes: &[u8], width: Option<u32>, out: &mut Vec<u8>) {
    let end = out.len() + bytes.len().max(width.map_or(0, |n| n as usize));
    out.extend_from_slice(bytes);
    out.resize(end, 0);
}

/// A string in its column's character set, a CHAR filled with spaces to
/// the bytes its longest value takes.
fn string(col: &ColumnSchema, s: &str, out: &mut Vec<u8>) -> Option<()> {
    let charset = charset_of(mysql_collation_name(col));
    let DataType::Char(n) = col.ty else {
        return encoded(charset, s, out);
    };
    let end = out.len() + (n * char_bytes(charset)) as usize;
    encoded(charset, s.trim_end_matches(' '), out)?;
    while out.len() < end {
        encoded(charset, " ", out)?;
    }
    Some(())
}

fn encoded(charset: &str, s: &str, out: &mut Vec<u8>) -> Option<()> {
    match charset {
        "utf8mb4" | "utf8mb3" => out.extend_from_slice(s.as_bytes()),
        "ascii" if s.is_ascii() => out.extend_from_slice(s.as_bytes()),
        "latin1" if s.is_ascii() => out.extend_from_slice(s.as_bytes()),
        "latin1" => {
            let all = crate::eval::mysql_latin1_text(&(0..=255).collect::<Vec<u8>>());
            for c in s.chars() {
                out.push(u8::try_from(all.chars().position(|l| l == c)?).ok()?);
            }
        }
        "utf16" | "ucs2" => out.extend(s.encode_utf16().flat_map(u16::to_be_bytes)),
        "utf16le" => out.extend(s.encode_utf16().flat_map(u16::to_le_bytes)),
        "utf32" => out.extend(s.chars().flat_map(|c| u32::from(c).to_be_bytes())),
        _ => return None,
    }
    Some(())
}
