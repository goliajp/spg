//! One element of a `numeric[]`: anything a numeric holds, a decimal that
//! fits an `i128`, a larger one, NaN or an infinity.

use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;

use crate::bignum::BigNumeric;
use crate::codec::Cursor;
use crate::{NumericKey, NumericKind, StorageError, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NumericCell {
    /// `scaled · 10^-scale`
    Finite {
        scaled: i128,
        scale: u16,
    },
    Big(Box<BigNumeric>),
    NaN,
    PosInf,
    NegInf,
}

impl NumericCell {
    /// The element as the numeric it is.
    #[must_use]
    pub fn to_value(&self) -> Value<'static> {
        match self {
            Self::Finite { scaled, scale } => Value::Numeric {
                scaled: *scaled,
                scale: *scale,
                kind: NumericKind::Finite,
            },
            Self::Big(b) => Value::NumericBig(b.clone()),
            Self::NaN => Value::numeric_special(NumericKind::NaN),
            Self::PosInf => Value::numeric_special(NumericKind::PosInf),
            Self::NegInf => Value::numeric_special(NumericKind::NegInf),
        }
    }

    /// A numeric as an element; `None` for any other value.
    #[must_use]
    pub fn from_value(v: &Value<'_>) -> Option<Self> {
        Some(match v {
            Value::Numeric {
                scaled,
                scale,
                kind,
            } => match kind {
                NumericKind::Finite => Self::Finite {
                    scaled: *scaled,
                    scale: *scale,
                },
                NumericKind::NaN => Self::NaN,
                NumericKind::PosInf => Self::PosInf,
                NumericKind::NegInf => Self::NegInf,
            },
            Value::NumericBig(b) => Self::Big(b.clone()),
            _ => return None,
        })
    }

    /// The element as the nearest float of type `T`, read from its decimal
    /// digits as PostgreSQL reads a numeric into one; past `T`'s range it
    /// is an infinity, and NaN and the infinities are themselves.
    #[must_use]
    pub fn to_float<T: core::str::FromStr>(&self) -> T {
        let text = match self {
            Self::Finite { scaled, scale } => format!("{scaled}e-{scale}"),
            Self::Big(b) => b.to_decimal_str(),
            Self::NaN => "NaN".into(),
            Self::PosInf => "inf".into(),
            Self::NegInf => "-inf".into(),
        };
        text.parse().ok().expect("a numeric reads as a float")
    }

    /// The key the element sorts by, its numeric's.
    #[must_use]
    pub fn key(&self) -> NumericKey {
        match self {
            Self::Finite { scaled, scale } => {
                NumericKey::from_numeric(*scaled, *scale, NumericKind::Finite)
            }
            Self::Big(b) => NumericKey::from_big(b),
            Self::NaN => NumericKey::from_numeric(0, 0, NumericKind::NaN),
            Self::PosInf => NumericKey::from_numeric(0, 0, NumericKind::PosInf),
            Self::NegInf => NumericKey::from_numeric(0, 0, NumericKind::NegInf),
        }
    }

    /// The bytes [`Self::write`] writes, its flag included.
    pub(crate) fn encoded_len(&self) -> usize {
        match self {
            Self::Finite { scale, .. } => 1 + 16 + if *scale > 255 { 2 } else { 1 },
            Self::Big(b) => 1 + big_len(b),
            Self::NaN | Self::PosInf | Self::NegInf => 1,
        }
    }

    /// The element's flag and body. Flags 0 and 2 are a decimal with a
    /// one- or two-byte scale, 1 a NULL, 3 a larger decimal (sign, scale,
    /// limb count, base-10^9 limbs), 4 NaN, 5 Infinity, 6 -Infinity.
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Finite { scaled, scale } => {
                if let Ok(narrow) = u8::try_from(*scale) {
                    out.push(0);
                    out.extend_from_slice(&scaled.to_le_bytes());
                    out.push(narrow);
                } else {
                    out.push(2);
                    out.extend_from_slice(&scaled.to_le_bytes());
                    out.extend_from_slice(&scale.to_le_bytes());
                }
            }
            Self::Big(b) => {
                out.push(3);
                write_big(out, b);
            }
            Self::NaN => out.push(4),
            Self::PosInf => out.push(5),
            Self::NegInf => out.push(6),
        }
    }

    /// One element as [`Self::write`] wrote it, `None` for a NULL.
    pub(crate) fn read(c: &mut Cursor<'_>) -> Result<Option<Self>, StorageError> {
        let mut scaled = |c: &mut Cursor<'_>| -> Result<i128, StorageError> {
            let bytes: [u8; 16] = c.take(16)?.try_into().expect("took 16");
            Ok(i128::from_le_bytes(bytes))
        };
        Ok(Some(match c.read_u8()? {
            0 => Self::Finite {
                scaled: scaled(c)?,
                scale: u16::from(c.read_u8()?),
            },
            1 => return Ok(None),
            2 => Self::Finite {
                scaled: scaled(c)?,
                scale: c.read_u16()?,
            },
            3 => Self::Big(Box::new(read_big(c)?)),
            4 => Self::NaN,
            5 => Self::PosInf,
            6 => Self::NegInf,
            other => {
                return Err(StorageError::Corrupt(format!(
                    "NUMERIC[] element flag: {other}"
                )));
            }
        }))
    }
}

/// A decimal past `i128`: sign, two-byte scale, limb count, base-10^9 limbs.
fn write_big(out: &mut Vec<u8>, b: &BigNumeric) {
    let (neg, limbs, scale) = b.parts();
    out.push(u8::from(neg));
    out.extend_from_slice(&scale.to_le_bytes());
    let count = u16::try_from(limbs.len()).expect("a numeric has at most 65535 limbs");
    out.extend_from_slice(&count.to_le_bytes());
    for limb in limbs {
        out.extend_from_slice(&limb.to_le_bytes());
    }
}

fn read_big(c: &mut Cursor<'_>) -> Result<BigNumeric, StorageError> {
    let neg = c.read_u8()? != 0;
    let scale = c.read_u16()?;
    let count = c.read_u16()?;
    let limbs = (0..count)
        .map(|_| c.read_u32())
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BigNumeric::from_parts(neg, limbs, scale))
}

fn big_len(b: &BigNumeric) -> usize {
    1 + 2 + 2 + 4 * b.parts().1.len()
}

/// A numeric value as a numeric column, or tag 8, writes it: a form byte,
/// 0 and 4 a decimal with a one- or two-byte scale (the value's own scale,
/// so an unconstrained column keeps each value's), 1 NaN, 2 Infinity,
/// 3 -Infinity, 5 a decimal past `i128`.
pub(crate) fn write_numeric(out: &mut Vec<u8>, v: &Value<'_>) {
    match v {
        Value::Numeric {
            scaled,
            scale,
            kind: NumericKind::Finite,
        } => {
            if let Ok(narrow) = u8::try_from(*scale) {
                out.push(0);
                out.extend_from_slice(&scaled.to_le_bytes());
                out.push(narrow);
            } else {
                out.push(4);
                out.extend_from_slice(&scaled.to_le_bytes());
                out.extend_from_slice(&scale.to_le_bytes());
            }
        }
        Value::Numeric { kind, .. } => out.push(match kind {
            NumericKind::NaN => 1,
            NumericKind::PosInf => 2,
            _ => 3,
        }),
        Value::NumericBig(b) => {
            out.push(5);
            write_big(out, b);
        }
        other => unreachable!("a numeric, not {other:?}"),
    }
}

/// The bytes [`write_numeric`] writes.
pub(crate) fn numeric_len(v: &Value<'_>) -> usize {
    match v {
        Value::Numeric {
            scale,
            kind: NumericKind::Finite,
            ..
        } => 1 + 16 + if *scale > 255 { 2 } else { 1 },
        Value::NumericBig(b) => 1 + big_len(b),
        _ => 1,
    }
}

/// A numeric as [`write_numeric`] wrote it.
pub(crate) fn read_numeric(c: &mut Cursor<'_>) -> Result<Value<'static>, StorageError> {
    let mut scaled = |c: &mut Cursor<'_>| -> Result<i128, StorageError> {
        let bytes: [u8; 16] = c.take(16)?.try_into().expect("took 16");
        Ok(i128::from_le_bytes(bytes))
    };
    let finite = |scaled, scale| Value::Numeric {
        scaled,
        scale,
        kind: NumericKind::Finite,
    };
    Ok(match c.read_u8()? {
        0 => finite(scaled(c)?, u16::from(c.read_u8()?)),
        4 => finite(scaled(c)?, c.read_u16()?),
        1 => Value::numeric_special(NumericKind::NaN),
        2 => Value::numeric_special(NumericKind::PosInf),
        3 => Value::numeric_special(NumericKind::NegInf),
        5 => Value::NumericBig(Box::new(read_big(c)?)),
        f => {
            return Err(StorageError::Corrupt(format!(
                "unknown NUMERIC form byte {f}"
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(cell: Option<NumericCell>) -> Option<NumericCell> {
        let mut out = Vec::new();
        match &cell {
            Some(c) => {
                c.write(&mut out);
                assert_eq!(out.len(), c.encoded_len());
            }
            None => out.push(1),
        }
        let mut cursor = Cursor::new(&out);
        let back = NumericCell::read(&mut cursor).unwrap();
        assert!(cursor.take(1).is_err(), "every byte read");
        back
    }

    #[test]
    fn each_kind_of_element_round_trips() {
        let big =
            BigNumeric::from_decimal_str("-123456789012345678901234567890123456789012.5").unwrap();
        for cell in [
            None,
            Some(NumericCell::Finite {
                scaled: -314,
                scale: 2,
            }),
            Some(NumericCell::Finite {
                scaled: 7,
                scale: 300,
            }),
            Some(NumericCell::Big(Box::new(big))),
            Some(NumericCell::NaN),
            Some(NumericCell::PosInf),
            Some(NumericCell::NegInf),
        ] {
            assert_eq!(round_trip(cell.clone()), cell);
        }
    }

    #[test]
    fn elements_written_before_larger_ones_existed_still_read() {
        // flag 0: scaled 150, one-byte scale 2; flag 2: scaled -1, scale 256
        let mut bytes = alloc::vec![0];
        bytes.extend_from_slice(&150i128.to_le_bytes());
        bytes.push(2);
        bytes.push(2);
        bytes.extend_from_slice(&(-1i128).to_le_bytes());
        bytes.extend_from_slice(&256u16.to_le_bytes());
        let mut cursor = Cursor::new(&bytes);
        assert_eq!(
            NumericCell::read(&mut cursor).unwrap(),
            Some(NumericCell::Finite {
                scaled: 150,
                scale: 2
            })
        );
        assert_eq!(
            NumericCell::read(&mut cursor).unwrap(),
            Some(NumericCell::Finite {
                scaled: -1,
                scale: 256
            })
        );
    }

    #[test]
    fn a_numeric_column_value_round_trips_in_each_form() {
        let big = BigNumeric::from_decimal_str("-1000000000000000000000000000000000000000.5");
        for v in [
            Value::Numeric {
                scaled: 15,
                scale: 1,
                kind: NumericKind::Finite,
            },
            Value::Numeric {
                scaled: 7,
                scale: 300,
                kind: NumericKind::Finite,
            },
            Value::numeric_special(NumericKind::NaN),
            Value::numeric_special(NumericKind::PosInf),
            Value::numeric_special(NumericKind::NegInf),
            Value::NumericBig(Box::new(big.unwrap())),
        ] {
            let mut out = Vec::new();
            write_numeric(&mut out, &v);
            assert_eq!(out.len(), numeric_len(&v));
            let mut cursor = Cursor::new(&out);
            assert_eq!(read_numeric(&mut cursor).unwrap(), v);
            assert!(cursor.take(1).is_err(), "every byte read");
        }
    }

    #[test]
    fn an_element_is_the_numeric_it_holds() {
        for v in [
            Value::Numeric {
                scaled: 15,
                scale: 1,
                kind: NumericKind::Finite,
            },
            Value::numeric_special(NumericKind::NaN),
            Value::numeric_special(NumericKind::NegInf),
            Value::NumericBig(Box::new(
                BigNumeric::from_decimal_str("1000000000000000000000000000000000000000").unwrap(),
            )),
        ] {
            assert_eq!(NumericCell::from_value(&v).unwrap().to_value(), v);
        }
        assert_eq!(NumericCell::from_value(&Value::Int(1)), None);
    }
}
