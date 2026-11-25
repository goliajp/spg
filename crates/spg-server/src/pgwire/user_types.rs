//! A result column of a user type: the oid its RowDescription names, and
//! its value in the binary format.

use spg_engine::WireType;
use spg_storage::{ColumnSchema, DataType, Value};

use super::encode_binary_cell;
use crate::ServerState;

/// The user type OIDs `cols` name (see `Engine::enum_type_oids`), asking
/// the engine only when a column is of a user type.
pub(super) fn enum_oids(
    state: &ServerState,
    tx_id: spg_engine::TxId,
    cols: &[ColumnSchema],
) -> Vec<u32> {
    if !cols.iter().any(has_user_type) {
        return Vec::new();
    }
    crate::handles::read(state).map_or_else(
        |_| Vec::new(),
        |mut e| e.seeing_tx(tx_id, |e| e.enum_type_oids(cols)),
    )
}

fn has_user_type(c: &ColumnSchema) -> bool {
    c.user_enum_type.is_some()
        || c.user_domain_type.is_some()
        || c.user_composite_type.is_some()
        || c.user_range_type.is_some()
        || c.record_fields.is_some()
        || matches!(c.ty, DataType::Vector { .. } | DataType::Hstore)
        || matches!(c.ty, DataType::ElemArray(e) if matches!(e.scalar(), DataType::Vector { .. } | DataType::Hstore))
}

/// Each column's type on the wire, where the catalog knows better than the
/// stored type; empty when no column is of a user type.
pub(super) fn wire_types(
    state: &ServerState,
    tx_id: spg_engine::TxId,
    cols: &[ColumnSchema],
) -> Vec<Option<spg_engine::WireType>> {
    if !cols.iter().any(has_user_type) {
        return Vec::new();
    }
    crate::handles::read(state).map_or_else(
        |_| Vec::new(),
        |mut e| e.seeing_tx(tx_id, |e| e.wire_types(cols)),
    )
}

/// A value laid out by its wire type, in the binary format: an array's
/// header names its elements' type, a record each field's.
pub(super) fn encode_binary_node(
    out: &mut Vec<u8>,
    node: Option<&spg_engine::WireNode>,
) -> Result<(), String> {
    use spg_engine::WireNode as N;
    let Some(node) = node else {
        out.extend_from_slice(&(-1i32).to_be_bytes());
        return Ok(());
    };
    let mut body = Vec::new();
    match node {
        N::Leaf(v, ty) => return encode_binary_cell(out, v, *ty),
        N::Array { elem_oid, items } => {
            let has_null = items.iter().any(Option::is_none);
            for x in [1, i32::from(has_null)] {
                body.extend_from_slice(&x.to_be_bytes());
            }
            body.extend_from_slice(&elem_oid.to_be_bytes());
            for x in [i32::try_from(items.len()).unwrap_or(i32::MAX), 1] {
                body.extend_from_slice(&x.to_be_bytes());
            }
            for item in items {
                encode_binary_node(&mut body, item.as_ref())?;
            }
        }
        N::Record(fields) => {
            body.extend_from_slice(
                &i32::try_from(fields.len())
                    .unwrap_or(i32::MAX)
                    .to_be_bytes(),
            );
            for (oid, f) in fields {
                body.extend_from_slice(&oid.to_be_bytes());
                encode_binary_node(&mut body, f.as_ref())?;
            }
        }
        _ => {
            return Err(String::from(
                "binary result format not implemented for this shape",
            ));
        }
    }
    out.extend_from_slice(&i32::try_from(body.len()).unwrap_or(i32::MAX).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(())
}

/// The first oid a type made here can have (`FirstNormalObjectId`).
pub(super) const FIRST_USER_OID: u32 = 16384;

/// A binary parameter of a type made here, laid out by its wire type,
/// read back as its text form for the engine to take as that type: an
/// enum's label, a record's `(a,b)`, an array's `{a,b}`.
pub(super) fn decode_binary_param(wire: &WireType, bytes: &[u8]) -> Result<Value<'static>, String> {
    Ok(text_of(wire, bytes)?.map_or(Value::Null, Value::text))
}

fn text_of(wire: &WireType, bytes: &[u8]) -> Result<Option<String>, String> {
    let mut r = Reader { bytes, at: 0 };
    match wire {
        WireType::Base {
            ty: DataType::Vector { encoding, .. },
            ..
        } => {
            let elems = if *encoding == spg_storage::VecEncoding::F16 {
                spg_engine::halfvec_recv(bytes)?
            } else {
                spg_engine::vector_recv(bytes)?
            };
            let parts: Vec<String> = elems.iter().map(f32::to_string).collect();
            Ok(Some(format!("[{}]", parts.join(","))))
        }
        WireType::Base {
            ty: DataType::Hstore,
            ..
        } => Ok(Some(spg_engine::format_hstore_text(
            &spg_engine::hstore_recv(bytes)?,
        ))),
        WireType::Base { ty, .. } => {
            let v = super::decode_binary_param(super::pg_type_oid(*ty), bytes)?;
            let arena = bumpalo::Bump::new();
            let utc = spg_engine::SessionTz::Utc;
            let text = super::value_to_pg_text(&v, Some(*ty), &arena, &Default::default(), &utc);
            Ok(text.map(String::from))
        }
        WireType::Record { fields, .. } => {
            let n = r.int()?;
            if usize::try_from(n).ok() != Some(fields.len()) {
                return Err(format!(
                    "binary record has {n} fields, the type {}",
                    fields.len()
                ));
            }
            let mut out = String::from("(");
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                r.int()?; // the field's oid, which the type already says
                if let Some(t) = r.item(f)? {
                    quoted(&mut out, &t, |c| {
                        matches!(c, ',' | '(' | ')' | '"' | '\\') || c.is_whitespace()
                    });
                }
            }
            out.push(')');
            Ok(Some(out))
        }
        WireType::Array { elem, .. } => {
            let dims = r.int()?;
            r.int()?; // has nulls
            r.int()?; // element oid
            let mut lens = Vec::new();
            for _ in 0..dims {
                lens.push(usize::try_from(r.int()?).map_err(|_| "negative array length")?);
                r.int()?; // lower bound
            }
            let mut out = String::new();
            nest(&mut r, elem, &lens, &mut out)?;
            Ok(Some(if lens.is_empty() {
                String::from("{}")
            } else {
                out
            }))
        }
        _ => Err(String::from(
            "binary parameter of this type is not supported",
        )),
    }
}

/// One dimension of an array: `{…}` of the next, or of its elements.
fn nest(
    r: &mut Reader<'_>,
    elem: &WireType,
    lens: &[usize],
    out: &mut String,
) -> Result<(), String> {
    let Some((&n, rest)) = lens.split_first() else {
        return Ok(());
    };
    out.push('{');
    for i in 0..n {
        if i > 0 {
            out.push(',');
        }
        if rest.is_empty() {
            match r.item(elem)? {
                None => out.push_str("NULL"),
                Some(t) => quoted(out, &t, |c| {
                    matches!(c, ',' | '{' | '}' | '"' | '\\') || c.is_whitespace()
                }),
            }
        } else {
            nest(r, elem, rest, out)?;
        }
    }
    out.push('}');
    Ok(())
}

/// `t`, double-quoted when empty, `NULL`, or holding a character `special`
/// says needs it.
fn quoted(out: &mut String, t: &str, special: impl Fn(char) -> bool) {
    if !t.is_empty() && !t.eq_ignore_ascii_case("null") && !t.chars().any(special) {
        out.push_str(t);
        return;
    }
    out.push('"');
    for c in t.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
}

struct Reader<'b> {
    bytes: &'b [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let end = end.ok_or("binary parameter is truncated")?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }

    fn int(&mut self) -> Result<i32, String> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// A length-prefixed item laid out as `wire`; `None` for NULL.
    fn item(&mut self, wire: &WireType) -> Result<Option<String>, String> {
        let len = self.int()?;
        let Ok(len) = usize::try_from(len) else {
            return Ok(None);
        };
        let bytes = self.take(len)?;
        text_of(wire, bytes)
    }
}
