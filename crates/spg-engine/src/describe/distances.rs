//! pgvector's distance operators answer double precision over a vector,
//! a halfvec or a bit string.

use spg_storage::DataType;

/// Whether one over a left operand of `lhs` is pgvector's.
pub(super) const fn over(lhs: DataType) -> bool {
    matches!(
        lhs,
        DataType::Vector { .. } | DataType::Bit(_) | DataType::BitVarying(_)
    )
}
