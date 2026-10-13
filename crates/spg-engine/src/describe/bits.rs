//! The bit-string operators and functions PostgreSQL 18.6 defines on `bit`
//! alone: a `bit varying` operand is read as `bit`, so `&`, `|`, `#`, `~`,
//! `<<`, `>>`, substring, overlay and set_bit answer `bit`, where `||`
//! answers `bit varying`. Of a bytea, substring, substr, overlay, set_bit
//! and set_byte answer bytea.

use spg_sql::ast::BinOp;
use spg_storage::DataType;

pub(super) fn is_bits(t: DataType) -> bool {
    matches!(t, DataType::Bit(_) | DataType::BitVarying(_))
}

/// The type of `op` over a left operand of `lhs`, when it is one of bit's
/// own (`<<` and `>>` parse as the inet containment operators).
pub(super) fn binary(op: &BinOp, lhs: DataType) -> Option<DataType> {
    let own = matches!(
        op,
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::InetContainedBy | BinOp::InetContains
    );
    (own && is_bits(lhs)).then_some(DataType::Bit(0))
}

/// The type the function `lc` answers of a first argument of `first`.
pub(super) fn function(lc: &str, first: DataType) -> Option<DataType> {
    match lc {
        "substring" | "overlay" | "set_bit" if is_bits(first) => Some(DataType::Bit(0)),
        "substring" | "substr" | "overlay" | "set_bit" | "set_byte" if first == DataType::Bytes => {
            Some(DataType::Bytes)
        }
        _ => None,
    }
}
