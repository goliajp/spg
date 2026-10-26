//! The binary forms of the extension types, as their own send and receive
//! functions write and read them: pgvector's `vector` (a 16-bit dimension
//! count, a 16-bit zero, then each element as a 4-byte float), `halfvec`
//! (the same with each element as its 2 bytes of half precision) and
//! `hstore` (a pair count, then each key and value length-prefixed, a NULL
//! value's length -1, in hstore's own order of its keys).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

/// A vector's binary form; `None` for a value that is not a vector.
#[must_use]
pub fn vector_send(v: &Value<'_>) -> Option<Vec<u8>> {
    let elems: Vec<f32> = match v {
        Value::Vector(x) => x.to_vec(),
        Value::HalfVector(h) => h.to_f32_vec(),
        Value::Sq8Vector(q) => spg_storage::quantize::dequantize(q),
        _ => return None,
    };
    let mut out = Vec::with_capacity(4 + elems.len() * 4);
    out.extend_from_slice(&u16::try_from(elems.len()).ok()?.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    for x in elems {
        out.extend_from_slice(&x.to_be_bytes());
    }
    Some(out)
}

/// A halfvec's binary form; `None` for a value that is not one.
#[must_use]
pub fn halfvec_send(v: &Value<'_>) -> Option<Vec<u8>> {
    let Value::HalfVector(h) = v else {
        return None;
    };
    let mut out = Vec::with_capacity(4 + h.bytes.len());
    out.extend_from_slice(&u16::try_from(h.dim()).ok()?.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    for b in h.bytes.as_chunks::<2>().0 {
        out.extend_from_slice(&u16::from_le_bytes(*b).to_be_bytes());
    }
    Some(out)
}

/// A halfvec's binary form read back, each element widened.
///
/// # Errors
/// Bytes that are not one.
pub fn halfvec_recv(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let short = || String::from("insufficient data left in message");
    let head = bytes.get(..4).ok_or_else(short)?;
    let dim = usize::from(u16::from_be_bytes([head[0], head[1]]));
    let body = &bytes[4..];
    if body.len() != dim * 2 {
        return Err(short());
    }
    Ok(body
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| {
            f32::from_bits(spg_storage::halfvec::f16_to_f32_bits(u16::from_be_bytes(
                *c,
            )))
        })
        .collect())
}

/// An hstore's binary form.
#[must_use]
pub fn hstore_send(pairs: &[(String, Option<String>)]) -> Vec<u8> {
    let mut sorted = pairs.to_vec();
    crate::conversions::hstore_order(&mut sorted);
    let len = |n: usize| i32::try_from(n).unwrap_or(i32::MAX).to_be_bytes();
    let mut out = Vec::new();
    out.extend_from_slice(&len(sorted.len()));
    for (k, v) in &sorted {
        out.extend_from_slice(&len(k.len()));
        out.extend_from_slice(k.as_bytes());
        match v {
            None => out.extend_from_slice(&(-1i32).to_be_bytes()),
            Some(v) => {
                out.extend_from_slice(&len(v.len()));
                out.extend_from_slice(v.as_bytes());
            }
        }
    }
    out
}

/// A vector's binary form read back.
///
/// # Errors
/// Bytes that are not one.
pub fn vector_recv(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let short = || String::from("insufficient data left in message");
    let head = bytes.get(..4).ok_or_else(short)?;
    let dim = usize::from(u16::from_be_bytes([head[0], head[1]]));
    let body = &bytes[4..];
    if body.len() != dim * 4 {
        return Err(short());
    }
    Ok(body
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_be_bytes(*c))
        .collect())
}

/// An hstore's binary form read back.
///
/// # Errors
/// Bytes that are not one.
pub fn hstore_recv(bytes: &[u8]) -> Result<Vec<(String, Option<String>)>, String> {
    let short = || String::from("insufficient data left in message");
    let mut at = 0usize;
    let mut int = |at: &mut usize| -> Result<i32, String> {
        let b = bytes.get(*at..*at + 4).ok_or_else(short)?;
        *at += 4;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let count = usize::try_from(int(&mut at)?).map_err(|_| short())?;
    let mut out = Vec::new();
    let mut text = |at: &mut usize, n: usize| -> Result<String, String> {
        let b = bytes.get(*at..*at + n).ok_or_else(short)?;
        *at += n;
        String::from_utf8(b.to_vec())
            .map_err(|_| String::from("invalid byte sequence for encoding \"UTF8\""))
    };
    for _ in 0..count {
        let klen = usize::try_from(int(&mut at)?)
            .map_err(|_| String::from("null value not allowed for hstore key"))?;
        let k = text(&mut at, klen)?;
        let v = match usize::try_from(int(&mut at)?) {
            Ok(n) => Some(text(&mut at, n)?),
            Err(_) => None,
        };
        out.push((k, v));
    }
    crate::conversions::hstore_order(&mut out);
    out.dedup_by(|b, a| a.0 == b.0);
    Ok(out)
}
