//! The binary form of the types the main encoder leaves out, as
//! PostgreSQL 18.6's send functions write them: the network, bit, `"char"`,
//! `timetz`, `pg_lsn`, `money`, geometric and text-search types, and arrays
//! of any element type, a one-dimensional array of none being the bare
//! header PostgreSQL writes for `'{}'`.

use spg_storage::{ArrayElem, DataType, Point2D, TsQueryAst, Value};

/// v7.39 (binary results) — is result column `i` binary under the
/// Bind's format-code list?
pub(super) fn col_is_binary(formats: &[i16], i: usize) -> bool {
    match formats.len() {
        0 => false,
        1 => formats[0] == 1,
        _ => formats.get(i).copied().unwrap_or(0) == 1,
    }
}

/// Writes `v`'s cell (its length, then its binary value); `None` when `v`
/// is of none of these types.
pub(super) fn send(out: &mut Vec<u8>, v: &Value<'_>) -> Option<Result<(), String>> {
    if super::range_binary::sends(v) {
        return Some(super::range_binary::send(v).map(|b| cell(out, &b)));
    }
    let payload = match v {
        Value::Inet { family, bits, addr } => inet(*family, *bits, false, addr),
        Value::Cidr { family, bits, addr } => inet(*family, *bits, true, addr),
        Value::Macaddr(a) => a.to_vec(),
        Value::Macaddr8(a) => a.to_vec(),
        Value::BitString { nbits, bytes } => [&nbits.to_be_bytes()[..], &bytes[..]].concat(),
        Value::Char1(c) => vec![*c],
        // the zone is sent as seconds west of UTC
        Value::TimeTz { us, offset_secs } => {
            [us.to_be_bytes().as_slice(), &(-offset_secs).to_be_bytes()].concat()
        }
        Value::PgLsn(n) => n.to_be_bytes().to_vec(),
        Value::Money(n) => n.to_be_bytes().to_vec(),
        Value::Point(p) => points(&[*p]),
        Value::Lseg(a, b) | Value::PgBox(a, b) => points(&[*a, *b]),
        Value::Path { points: p, closed } => {
            let n = i32::try_from(p.len()).ok()?;
            [&[u8::from(*closed)], &n.to_be_bytes()[..], &points(p)].concat()
        }
        Value::Polygon(p) => [&i32::try_from(p.len()).ok()?.to_be_bytes()[..], &points(p)].concat(),
        Value::Line { a, b, c } => [a, b, c].iter().flat_map(|f| f.to_be_bytes()).collect(),
        Value::Circle { center, radius } => {
            [points(&[*center]), radius.to_be_bytes().to_vec()].concat()
        }
        Value::TsVector(lexemes) => tsvector(lexemes)?,
        Value::TsQuery(q) => {
            let mut items = Vec::new();
            tsquery(q, &mut items);
            [&count(&items, |_| 1).to_be_bytes()[..], &items.concat()].concat()
        }
        _ => return arrays(out, v),
    };
    cell(out, &payload);
    Some(Ok(()))
}

/// PostgreSQL uses the same binary layout for pg_snapshot and txid_snapshot.
pub(super) fn snapshot(text: &str) -> Result<Vec<u8>, String> {
    let invalid_snapshot = || format!("invalid transaction snapshot: {text}");
    let mut parts = text.splitn(3, ':');
    let mut number = || {
        parts
            .next()
            .and_then(|part| part.parse::<u64>().ok())
            .ok_or_else(invalid_snapshot)
    };
    let (xmin, xmax) = (number()?, number()?);
    let active = parts.next().ok_or_else(invalid_snapshot)?;
    let active_ids = active.split(',').filter(|_| !active.is_empty());
    let mut bytes = Vec::with_capacity(20 + active_ids.clone().count() * 8);
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&xmin.to_be_bytes());
    bytes.extend_from_slice(&xmax.to_be_bytes());
    for id in active_ids {
        let id = id.parse::<u64>().map_err(|_| invalid_snapshot())?;
        bytes.extend_from_slice(&id.to_be_bytes());
    }
    let count = i32::try_from((bytes.len() - 20) / 8).map_err(|_| invalid_snapshot())?;
    bytes[..4].copy_from_slice(&count.to_be_bytes());
    Ok(bytes)
}

fn cell(out: &mut Vec<u8>, payload: &[u8]) {
    let len = i32::try_from(payload.len()).expect("a cell under 2 GiB");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
}

fn inet(family: u8, bits: u8, is_cidr: bool, addr: &[u8; 16]) -> Vec<u8> {
    let (af, n) = if family == 4 { (2, 4) } else { (3, 16) };
    [
        &[af, bits, u8::from(is_cidr), n][..],
        &addr[..usize::from(n)],
    ]
    .concat()
}

fn points(p: &[Point2D]) -> Vec<u8> {
    p.iter()
        .flat_map(|p| [p.x.to_be_bytes(), p.y.to_be_bytes()])
        .flatten()
        .collect()
}

fn count<T>(items: &[T], f: impl Fn(&T) -> usize) -> i32 {
    i32::try_from(items.iter().map(f).sum::<usize>()).expect("fewer than 2^31 items")
}

/// Each lexeme with its positions, each one's weight in its top two bits.
fn tsvector(lexemes: &[spg_storage::TsLexeme]) -> Option<Vec<u8>> {
    let mut out = count(lexemes, |_| 1).to_be_bytes().to_vec();
    for l in lexemes {
        out.extend_from_slice(l.word.as_bytes());
        out.push(0);
        out.extend_from_slice(&u16::try_from(l.positions.len()).ok()?.to_be_bytes());
        for p in &l.positions {
            out.extend_from_slice(&((u16::from(p.weight) << 14) | p.pos).to_be_bytes());
        }
    }
    Some(out)
}

/// The query's items in prefix order, an operator's right operand before its left.
fn tsquery(q: &TsQueryAst, items: &mut Vec<Vec<u8>>) {
    let op = |code: u8| vec![2, code];
    match q {
        TsQueryAst::Term { word, weight_mask } => {
            let mut b = vec![1, weight_mask & 0x0f, u8::from(weight_mask & 0x10 != 0)];
            b.extend_from_slice(word.as_bytes());
            b.push(0);
            items.push(b);
        }
        TsQueryAst::Not(a) => {
            items.push(op(1));
            tsquery(a, items);
        }
        TsQueryAst::And(l, r) | TsQueryAst::Or(l, r) => {
            items.push(op(if matches!(q, TsQueryAst::And(..)) {
                2
            } else {
                3
            }));
            tsquery(r, items);
            tsquery(l, items);
        }
        TsQueryAst::Phrase {
            left,
            right,
            distance,
        } => {
            items.push([&op(4)[..], &distance.to_be_bytes()].concat());
            tsquery(right, items);
            tsquery(left, items);
        }
    }
}

/// An array of these types, or of the elements an `ElemArray` holds as text.
fn arrays(out: &mut Vec<u8>, v: &Value<'_>) -> Option<Result<(), String>> {
    let opt = |v: Option<Value<'static>>| v.unwrap_or(Value::Null);
    let (oid, ty, dims, items): (u32, DataType, Vec<usize>, Vec<Value<'static>>) = match v {
        Value::RealArray(a) => flat(700, DataType::Real, a, |x| Value::Real(*x)),
        Value::TimeArray(a) => flat(1083, DataType::Time, a, |x| Value::Time(*x)),
        Value::TimeTzArray(a) => flat(1266, DataType::TimeTz, a, |&(us, offset_secs)| {
            Value::TimeTz { us, offset_secs }
        }),
        Value::InetArray(a) => flat(869, DataType::Inet, a, |&(family, bits, addr)| {
            Value::Inet { family, bits, addr }
        }),
        Value::XmlArray(a) => flat(142, DataType::Xml, a, |s| Value::text(s.clone())),
        Value::MoneyArray(a) => flat(790, DataType::Money, a, |x| Value::Money(*x)),
        Value::IntArray2D(r) => square(23, DataType::Int, r, |x| Value::Int(*x)),
        Value::BigIntArray2D(r) => square(20, DataType::BigInt, r, |x| Value::BigInt(*x)),
        Value::TextArray2D(r) => square(25, DataType::Text, r, |s| Value::text(s.clone())),
        Value::BoolArray2D(r) => square(16, DataType::Bool, r, |x| Value::Bool(*x)),
        // pgvector's and hstore's arrays go out as text[]
        Value::ElemArray(ArrayElem::Vector | ArrayElem::Halfvec | ArrayElem::Hstore, a) => {
            flat(25, DataType::Text, a, |s| Value::text(s.clone()))
        }
        Value::ElemArray(e, a) => {
            let items = spg_engine::range_user::array_items(v)?;
            (
                e.elem_oid(),
                e.scalar(),
                vec![a.len()],
                items.into_iter().map(opt).collect(),
            )
        }
        _ => return None,
    };
    Some(array(out, oid, ty, &dims, &items))
}

type Parts = (u32, DataType, Vec<usize>, Vec<Value<'static>>);

fn flat<T>(oid: u32, ty: DataType, a: &[Option<T>], f: impl Fn(&T) -> Value<'static>) -> Parts {
    let items = a
        .iter()
        .map(|x| x.as_ref().map_or(Value::Null, &f))
        .collect();
    (oid, ty, vec![a.len()], items)
}

fn square<T>(
    oid: u32,
    ty: DataType,
    rows: &[Vec<Option<T>>],
    f: impl Fn(&T) -> Value<'static>,
) -> Parts {
    let cols = rows.first().map_or(0, Vec::len);
    let items = rows
        .iter()
        .flatten()
        .map(|x| x.as_ref().map_or(Value::Null, &f))
        .collect();
    (oid, ty, vec![rows.len(), cols], items)
}

/// The array header (dimensions, whether any element is NULL, element
/// type, each dimension's length and lower bound 1) and each element's cell.
fn array(
    out: &mut Vec<u8>,
    oid: u32,
    ty: DataType,
    dims: &[usize],
    items: &[Value<'_>],
) -> Result<(), String> {
    let dims: &[usize] = if items.is_empty() { &[] } else { dims };
    let mut b = Vec::new();
    let has_null = items.iter().any(Value::is_null);
    for n in [dims.len(), usize::from(has_null)] {
        b.extend_from_slice(
            &i32::try_from(n)
                .map_err(|_| "too many dimensions")?
                .to_be_bytes(),
        );
    }
    b.extend_from_slice(&oid.to_be_bytes());
    for d in dims {
        b.extend_from_slice(
            &i32::try_from(*d)
                .map_err(|_| "too many elements")?
                .to_be_bytes(),
        );
        b.extend_from_slice(&1i32.to_be_bytes());
    }
    for item in items {
        super::encode_binary_cell(&mut b, item, ty)?;
    }
    cell(out, &b);
    Ok(())
}
