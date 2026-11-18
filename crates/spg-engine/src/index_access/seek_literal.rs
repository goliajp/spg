use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::DataType;

/// The literal a seek probes with: a bare one, or a constant folded with
/// its type kept (`'x'::text`, `'…'::uuid`) when that type is the
/// column's own, so the probe means what the comparison means.
///
/// `ty` is the column's type, or `None` for an expression index, whose
/// key the caller checks against the probe itself. A cast to another
/// type is not seekable: `n = '1'::text` on an integer column must reach
/// the comparison, which refuses it.
pub(crate) fn seek_literal(e: &Expr, ty: Option<DataType>) -> Option<&Literal> {
    if let Expr::Literal(l) = e {
        return Some(l);
    }
    let target = crate::constfold::kept_type(e)?;
    let Expr::Cast { expr, .. } = e else {
        return None;
    };
    let fits = matches!(
        (target, ty),
        (
            CastTarget::Text,
            None | Some(DataType::Text | DataType::Varchar(_))
        ) | (CastTarget::Uuid, Some(DataType::Uuid))
            | (CastTarget::Bytea, Some(DataType::Bytes))
    );
    match expr.as_ref() {
        Expr::Literal(l) if fits => Some(l),
        _ => None,
    }
}
