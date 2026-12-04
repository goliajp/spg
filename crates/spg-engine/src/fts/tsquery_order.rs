//! A tsquery's total order, as PostgreSQL 18.6's btree sorts it (and as its
//! `=` and `<` compare): fewer nodes first, then fewer lexeme bytes, then
//! node by node from the root, an operator's right operand before its
//! left. An operator sorts before a lexeme; operators sort
//! `<N>` < `|` < `&` < `!`, a larger distance first; lexemes by their
//! CRC-32 as a signed number, then length, then bytes. A lexeme's weights
//! and prefix mark do not count: `'a:B' = 'a:*'`.

use spg_storage::TsQueryAst as Q;

use crate::orderby::OrderKey;

/// The CRC-32 with the reflected polynomial 0xEDB88320, starting from and
/// finishing with all ones.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xFFFF_FFFF
}

fn int(n: usize) -> OrderKey {
    OrderKey::Int(i128::try_from(n).unwrap_or(i128::MAX))
}

/// Each node from `ast` down, right operand first, and the lexeme bytes.
fn nodes(ast: &Q, out: &mut alloc::vec::Vec<OrderKey>, bytes: &mut usize) {
    use OrderKey::{Array, Bytes, Int};
    let op = |rank: i128, distance: i128| Array(alloc::vec![Int(0), Int(rank), Int(-distance)]);
    match ast {
        Q::Term { word, .. } => {
            *bytes += word.len();
            let crc = i128::from(crc32(word.as_bytes()).cast_signed());
            let w = word.as_bytes().to_vec();
            out.push(Array(alloc::vec![
                Int(1),
                Int(crc),
                int(w.len()),
                Bytes(w.into())
            ]));
        }
        Q::Not(x) => {
            out.push(op(3, 0));
            nodes(x, out, bytes);
        }
        Q::And(l, r) | Q::Or(l, r) => {
            out.push(op(if matches!(ast, Q::Or(..)) { 1 } else { 2 }, 0));
            nodes(r, out, bytes);
            nodes(l, out, bytes);
        }
        Q::Phrase {
            left,
            right,
            distance,
        } => {
            out.push(op(0, i128::from(*distance)));
            nodes(right, out, bytes);
            nodes(left, out, bytes);
        }
    }
}

/// `ast`'s sort key.
pub(crate) fn order_key(ast: &Q) -> OrderKey {
    let (mut items, mut bytes) = (alloc::vec::Vec::new(), 0);
    nodes(ast, &mut items, &mut bytes);
    let mut key = alloc::vec![int(items.len()), int(bytes)];
    key.extend(items);
    OrderKey::Array(key)
}

/// How `a` and `b` sort.
pub(crate) fn cmp(a: &Q, b: &Q) -> core::cmp::Ordering {
    crate::orderby::order_key_elem_cmp(&order_key(a), &order_key(b))
}

/// A grouping key for `ast`, equal for two queries exactly when `=` holds.
pub(crate) fn group_key(ast: &Q, out: &mut alloc::string::String) {
    use core::fmt::Write;
    match ast {
        Q::Term { word, .. } => {
            let _ = write!(out, "w{}:{word}", word.len());
        }
        Q::Not(x) => {
            out.push('!');
            group_key(x, out);
        }
        Q::And(l, r)
        | Q::Or(l, r)
        | Q::Phrase {
            left: l, right: r, ..
        } => {
            match ast {
                Q::And(..) => out.push('&'),
                Q::Or(..) => out.push('|'),
                _ => out.push('<'),
            }
            if let Q::Phrase { distance, .. } = ast {
                let _ = write!(out, "{distance}>");
            }
            group_key(r, out);
            group_key(l, out);
        }
    }
    out.push('|');
}
