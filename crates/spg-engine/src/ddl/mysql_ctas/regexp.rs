//! The column a regexp_substr or regexp_replace result makes in a MySQL
//! table created from a SELECT.

use alloc::string::String;

use spg_sql::ast::{Expr, SelectStatement};
use spg_sql::mysql_column::MysqlLobSize;
use spg_storage::{ColumnSchema, DataType, MysqlBinary};

use crate::mysql_derived::regexp_shape::{Outcome, Shape};
use crate::mysql_origins::Ctx;

/// A column a regexp_substr or regexp_replace result makes.
struct Made {
    ty: DataType,
    binary: Option<MysqlBinary>,
    size: Option<MysqlLobSize>,
    collation: Option<String>,
    not_null: bool,
}

/// Gives `column` the type MySQL makes for `expr`, a regexp_substr or
/// regexp_replace call computed in `select`; `derived` when it is read by
/// name through a derived table, a WITH query or a view. `false`, and the
/// column as it was, for any other expression and a shape not known.
pub(super) fn regexp_column(
    expr: &Expr,
    select: &SelectStatement,
    cx: &Ctx<'_>,
    derived: bool,
    column: &mut ColumnSchema,
) -> bool {
    let Expr::FunctionCall { name, args, .. } = expr else {
        return false;
    };
    let shape = |s: &Shape<'_>| made(s, derived);
    let Some(made) = crate::mysql_derived::regexp_shape::of_item(name, args, select, cx, shape)
    else {
        return false;
    };
    let name = core::mem::take(&mut column.name);
    *column = ColumnSchema::new(name, made.ty, !made.not_null);
    column.mysql_binary = made.binary;
    let empty = made.ty == DataType::Varchar(0) || made.binary.is_some_and(|b| b.len == 0);
    if made.size.is_some() || empty {
        let decl = column.mysql.get_or_insert_default();
        (decl.size, decl.empty) = (made.size, empty);
    }
    if let Some(collation) = made.collation {
        column.collation = if crate::collate::folds_case(&collation) {
            spg_storage::Collation::CaseInsensitive
        } else {
            spg_storage::Collation::Binary
        };
        column.collation_name = Some(collation);
    }
    true
}

/// A character result is a VARCHAR up to 512 characters, then a TEXT up to
/// 65535 bytes, then a LONGTEXT, or a MEDIUMTEXT up to 16777215 bytes when
/// `derived`; a binary one a VARBINARY, BLOB or LONGBLOB at the same widths,
/// and between BLOB and LONGBLOB unknown when `derived`. Only a binary
/// regexp_replace of operands that cannot be NULL is NOT NULL.
fn made(shape: &Shape<'_>, derived: bool) -> Option<Made> {
    let wide = |bytes: u32| match bytes {
        0..=65_535 => Some(MysqlLobSize::Plain),
        65_536..=16_777_215 if derived => None,
        _ => Some(MysqlLobSize::Long),
    };
    Some(match shape.outcome {
        Outcome::Char { collation, chars } => {
            let bytes = chars.saturating_mul(crate::mysql_decl::char_bytes(
                crate::mysql_decl::charset_of(collation),
            ));
            let (ty, size) = if chars <= 512 {
                (DataType::Varchar(chars), None)
            } else {
                let size = wide(bytes).unwrap_or(MysqlLobSize::Medium);
                (DataType::Text, Some(size))
            };
            Made {
                ty,
                binary: None,
                size,
                collation: Some(collation.into()),
                not_null: false,
            }
        }
        Outcome::Binary { bytes } => {
            let (binary, size) = if bytes <= 512 {
                let binary = MysqlBinary {
                    len: bytes,
                    fixed: false,
                };
                (Some(binary), None)
            } else {
                (None, Some(wide(bytes)?))
            };
            Made {
                ty: DataType::Bytes,
                binary,
                size,
                collation: None,
                not_null: shape.replace && shape.not_null?,
            }
        }
        Outcome::Mismatch { .. } => return None,
    })
}
