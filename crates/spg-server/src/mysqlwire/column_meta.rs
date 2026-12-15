//! A result column's MySQL type, character set, flags and length.

use spg_storage::{ColumnSchema, DataType, ResultKind, Value};

/// The type a column is sent as: MySQL's BIGINT for an integer or truth
/// value an expression computes (`1`, `coalesce(i, 0)`, `i > 0`), the
/// column's own for one read from a column.
pub(super) fn wire_type(c: &ColumnSchema) -> DataType {
    match c.ty {
        DataType::Bool | DataType::SmallInt | DataType::Int if c.result_kind.widens() => {
            DataType::BigInt
        }
        ty => ty,
    }
}

/// A column's MySQL type, which a timestamp column's declaration decides:
/// DATETIME (`now()` too), or TIMESTAMP for one declared so; and TIME, and
/// BINARY(n) / VARBINARY(n) MySQL's STRING / VAR_STRING of bytes.
pub(super) fn mysql_column_type(c: &ColumnSchema) -> u8 {
    match c.result_kind {
        ResultKind::NullLiteral => return 0x06,
        ResultKind::MysqlString(ty) => return ty,
        _ => {}
    }
    if let Some(b) = c.mysql_binary {
        return if b.fixed { 0xfe } else { 0xfd };
    }
    if let Some((ty, ..)) = mysql_int(c) {
        return ty;
    }
    match wire_type(c) {
        DataType::Timestamp | DataType::Timestamptz if !c.mysql_declared_timestamp => 0x0c,
        DataType::Time => 0x0b,
        // CHAR is MySQL's STRING, VARCHAR its VAR_STRING
        DataType::Char(_) => 0xfe,
        ty => mysql_field_type(ty),
    }
}

/// A column's length, a temporal one's by its fractional seconds:
/// `DATETIME` 19, `DATETIME(3)` 23, `TIME` 10.
pub(super) fn mysql_column_length(c: &ColumnSchema) -> u32 {
    let fraction = c
        .mysql_fsp
        .filter(|f| *f > 0)
        .map_or(0, |f| u32::from(f) + 1);
    if c.result_kind == ResultKind::NullLiteral {
        return 0;
    }
    if let Some(b) = c.mysql_binary {
        return b.len;
    }
    if let Some(z) = c.mysql_origin.as_deref().and_then(|o| o.zerofill) {
        return u32::from(z.width);
    }
    if let Some(len) = c.mysql_len {
        return len;
    }
    if let Some((_, len, _)) = mysql_int(c) {
        return len;
    }
    match c.ty {
        DataType::Timestamp | DataType::Timestamptz => 19 + fraction,
        DataType::Time => 10 + fraction,
        // its digits, a point and a sign
        DataType::Numeric { precision, scale } if precision > 0 => {
            let origin = c.mysql_origin.as_deref();
            let unsigned = c.is_unsigned || origin.is_some_and(|o| o.flags & 0x20 != 0);
            u32::from(precision) + u32::from(scale > 0) + u32::from(!unsigned)
        }
        _ => column_length_for(wire_type(c)),
    }
}

pub(super) fn mysql_field_type(ty: DataType) -> u8 {
    match ty {
        DataType::Bool => 0x01,     // MYSQL_TYPE_TINY
        DataType::SmallInt => 0x02, // MYSQL_TYPE_SHORT
        DataType::Int => 0x03,      // MYSQL_TYPE_LONG
        DataType::BigInt => 0x08,   // MYSQL_TYPE_LONGLONG
        DataType::Float => 0x05,    // MYSQL_TYPE_DOUBLE
        // v7.39.2 — a 4-byte float. `Real` was absent from this map and
        // fell to the VAR_STRING catch-all below, while
        // `encode_binary_value` wrote four raw little-endian bytes for
        // it: a prepared-statement client was told "string" and handed
        // a float's bytes, and read them as text. Nothing declared a
        // Real column on the MySQL wire until FLOAT stopped widening to
        // 8 bytes, which is what brought it into view.
        DataType::Real => 0x04,      // MYSQL_TYPE_FLOAT
        DataType::Date => 0x0a,      // MYSQL_TYPE_DATE
        DataType::Timestamp => 0x07, // MYSQL_TYPE_TIMESTAMP
        DataType::Timestamptz => 0x07,
        DataType::Json | DataType::Jsonb => 0xf5, // MYSQL_TYPE_JSON
        DataType::Numeric { .. } => 0xf6,         // MYSQL_TYPE_NEWDECIMAL
        DataType::Bytes => 0xfc,                  // MYSQL_TYPE_BLOB
        // Everything else (Text, Char, Varchar, Uuid, vectors,
        // arrays, ts*, range, hstore, money, time*) decodes as a
        // varchar-string on the wire — clients see the engine's
        // canonical text rendering.
        _ => 0xfd, // MYSQL_TYPE_VAR_STRING
    }
}
/// A date or time column, which MySQL flags BINARY.
pub(super) fn temporal_column(ty: DataType) -> bool {
    matches!(
        ty,
        DataType::Date
            | DataType::Time
            | DataType::Timestamp
            | DataType::Timestamptz
            | DataType::Year
    )
}
/// A column MySQL sends in the `binary` character set.
pub(super) fn binary_column(ty: DataType) -> bool {
    temporal_column(ty)
        || matches!(
            ty,
            DataType::Bool
                | DataType::SmallInt
                | DataType::Int
                | DataType::BigInt
                | DataType::Real
                | DataType::Float
                | DataType::Numeric { .. }
                | DataType::Bytes
        )
}
pub(super) fn column_length_for(ty: DataType) -> u32 {
    match ty {
        // characters, four bytes each in utf8mb4
        DataType::Varchar(n) | DataType::Char(n) => n.saturating_mul(4),
        DataType::Bool => 1,
        DataType::SmallInt => 6,
        DataType::Int => 11,
        DataType::BigInt => 20,
        DataType::Float => 22,
        DataType::Real => 12,
        DataType::Date => 10,
        DataType::Timestamp | DataType::Timestamptz => 26,
        DataType::Numeric { precision, .. } => u32::from(precision) + 2,
        // Large pad for text-shaped — most clients only use this
        // as an upper bound for column display width.
        _ => 16_777_215,
    }
}

/// A MySQL integer or YEAR column, or a value MySQL types so: its MySQL type, length and
/// binary-protocol width in bytes, which the widened storage type (TINYINT in an
/// i16, INT UNSIGNED in an i64, BIGINT UNSIGNED in a numeric) does not give.
pub(super) fn mysql_int(c: &ColumnSchema) -> Option<(u8, u32, usize)> {
    use spg_storage::MysqlIntWidth as W;
    let u = c.is_unsigned;
    Some(match (c.mysql_int_width, c.ty) {
        (Some(W::Tiny), _) => (0x01, if u { 3 } else { 4 }, 1),
        (Some(W::Small), _) => (0x02, if u { 5 } else { 6 }, 2),
        (None, DataType::SmallInt) => (0x02, 6, 2),
        (Some(W::Medium), _) => (0x09, if u { 8 } else { 9 }, 4),
        (Some(W::Int), _) => (0x03, if u { 10 } else { 11 }, 4),
        (Some(W::Big), _) => (0x08, 20, 8),
        (None, DataType::Year) => (0x0d, 4, 2),
        _ => return None,
    })
}

/// Writes integer `v` in `width` little-endian bytes; false when `v` is no integer.
pub(super) fn encode_int_width(out: &mut Vec<u8>, v: &Value, width: usize) -> bool {
    let n: i128 = match v {
        Value::SmallInt(n) => (*n).into(),
        Value::Int(n) => (*n).into(),
        Value::BigInt(n) => (*n).into(),
        Value::Year(n) => (*n).into(),
        // `sign(i)` and `floor(i)`, computed as a double
        Value::Float(f) if f.fract() == 0.0 => *f as i128,
        Value::Numeric {
            scaled, scale: 0, ..
        } => *scaled,
        _ => return false,
    };
    out.extend_from_slice(&n.to_le_bytes()[..width]);
    true
}

/// Writes an integer as wide as its declared type, else its own.
pub(super) fn encode_binary_int(out: &mut Vec<u8>, v: &Value, declared: Option<DataType>) {
    let n = match v {
        Value::SmallInt(n) => i64::from(*n),
        Value::Int(n) => i64::from(*n),
        Value::BigInt(n) => *n,
        _ => return,
    };
    match (declared, v) {
        (Some(DataType::BigInt), _) | (_, Value::BigInt(_)) => {
            out.extend_from_slice(&n.to_le_bytes())
        }
        (Some(DataType::Int), _) | (_, Value::Int(_)) => {
            out.extend_from_slice(&i32::try_from(n).unwrap_or_default().to_le_bytes());
        }
        _ => out.extend_from_slice(&i16::try_from(n).unwrap_or_default().to_le_bytes()),
    }
}

/// A value of a DECIMAL MySQL computed, padded to the scale it prints it at:
/// `coalesce(i, d)` of a DECIMAL(5,2) is 3.00.
pub(super) fn padded(v: &Value<'_>, c: &ColumnSchema) -> Option<Value<'static>> {
    let want = c.mysql_pad_scale?;
    let (scaled, have) = match v {
        Value::SmallInt(n) => (i128::from(*n), 0),
        Value::Int(n) => (i128::from(*n), 0),
        Value::BigInt(n) => (i128::from(*n), 0),
        Value::Numeric {
            scaled,
            scale,
            kind: spg_storage::NumericKind::Finite,
        } => (*scaled, *scale),
        _ => return None,
    };
    let pad = 10_i128.checked_pow(u32::from(want.checked_sub(have)?))?;
    Some(Value::Numeric {
        scaled: scaled.checked_mul(pad)?,
        scale: want,
        kind: spg_storage::NumericKind::Finite,
    })
}

/// A ZEROFILL column's value as MySQL prints it: a `FLOAT(m,d)` at its `d`
/// places, then padded with leading zeros to the column's width.
pub(super) fn zerofilled(v: &Value<'_>, text: &str, z: spg_storage::MysqlZerofill) -> String {
    let places = z.places.map(usize::from);
    match (v, places) {
        (Value::Real(x), Some(p)) => z.pad(&format!("{x:.p$}")),
        (Value::Float(x), Some(p)) => z.pad(&format!("{x:.p$}")),
        _ => z.pad(text),
    }
}

/// A ZEROFILL DECIMAL in a binary-protocol row: its text, padded as the text
/// protocol pads it. An integer or a float goes as its binary value, and the
/// client pads it from the column's flags and length.
pub(super) fn encode_zerofilled_decimal(
    out: &mut Vec<u8>,
    v: &Value<'_>,
    c: &ColumnSchema,
) -> bool {
    let zerofill = c.mysql_origin.as_deref().and_then(|o| o.zerofill);
    let (Some(z), Value::Numeric { .. }) = (zerofill, v) else {
        return false;
    };
    super::encode_lenenc_string(out, z.pad(&super::value_to_mysql_text(v)).as_bytes());
    true
}

/// NOT_NULL, BLOB and BINARY, as MySQL 9.7 sets them, and the source column's key flags.
pub(super) fn column_flags(
    c: &ColumnSchema,
    origin: Option<&spg_storage::MysqlOrigin>,
    binary: bool,
) -> u16 {
    u16::from(!c.nullable)
    | origin.map_or(0, |o| o.flags)
    | if c.is_unsigned { 0x20 } else { 0 }
    | if origin.is_some_and(|o| o.zerofill.is_some()) {
        0x60
    } else {
        0
    }
    // a YEAR column is UNSIGNED ZEROFILL, `year(d)` only UNSIGNED
    | match c.ty {
        DataType::Year if c.result_kind.widens() => 0x20,
        DataType::Year => 0x60,
        _ => 0,
    }
    | if matches!(c.ty, DataType::Bytes) {
        // a BINARY(n) or VARBINARY(n) is bytes, not a BLOB, and so is a computed binary string
        if c.mysql_binary.is_some() || matches!(c.result_kind, ResultKind::MysqlString(_)) {
            0x80
        } else {
            0x10 | 0x80
        }
    } else {
        0
    }
    | if (temporal_column(c.ty) && c.ty != DataType::Year)
        || (binary && c.result_kind.binary_number())
    {
        0x80
    } else {
        0
    }
}

/// The decimals byte: 31 ("no fixed decimal point") for a float and a
/// computed string, a decimal's scale, a temporal column's fractional
/// seconds, the places a ZEROFILL `FLOAT(m,d)` prints.
pub(super) fn decimals(c: &ColumnSchema) -> u8 {
    let places = c.mysql_origin.as_deref().and_then(|o| o.zerofill?.places);
    let decimals = match wire_type(c) {
        _ if matches!(c.result_kind, ResultKind::MysqlString(_)) => 0x1f,
        DataType::Float => 0x1f,
        // the protocol's decimals byte is a u8; a scale past it saturates
        // rather than truncating to a wrong small number
        DataType::Numeric { scale, .. } => u8::try_from(scale).unwrap_or(0x1f),
        _ if temporal_column(c.ty) && c.ty != DataType::Year => c.mysql_fsp.unwrap_or(0),
        _ => 0x00,
    };
    places.unwrap_or(decimals)
}

/// Turn each string regexp_substr and regexp_replace made of binary
/// operands into what goes out: it is latin1 to MySQL, which sends it in
/// the character set the session asked its results in, though it declares
/// the column binary. With none asked for (`NULL`, `binary`) and in latin1
/// itself the bytes go out as they are.
pub(super) fn recode_made_strings(
    columns: &[ColumnSchema],
    rows: &mut [spg_storage::Row],
    results: &str,
) {
    let recode: fn(&[u8]) -> Vec<u8> = match results {
        "utf8mb4" | "utf8mb3" | "utf8" => |b| spg_engine::eval::mysql_latin1_text(b).into_bytes(),
        "ascii" => |b| {
            (b.iter())
                .map(|b| if b.is_ascii() { *b } else { b'?' })
                .collect()
        },
        _ => return,
    };
    for (i, c) in columns.iter().enumerate() {
        if !matches!(c.result_kind, ResultKind::MysqlString(_)) {
            continue;
        }
        for row in rows.iter_mut() {
            if let Value::Bytes(b) = &row.values[i]
                && !b.is_ascii()
            {
                row.values[i] = Value::bytes(recode(b));
            }
        }
    }
}
