//! The integer type a MySQL column declares, held by a type that has every
//! value of it: an UNSIGNED one reaches past the signed type of its width.

use spg_sql::ast::MysqlIntWidth as Declared;
use spg_storage::{ColumnSchema, DataType, MysqlIntWidth as W};

pub(super) fn apply(declared: Option<Declared>, unsigned: bool, col: &mut ColumnSchema) {
    col.is_unsigned = unsigned;
    col.mysql_int_width = declared.map(|w| match w {
        Declared::Tiny | Declared::Boolean => W::Tiny,
        Declared::Medium => W::Medium,
        Declared::Small => W::Small,
        Declared::Int => W::Int,
        Declared::Big => W::Big,
    });
    // `TINYINT(1) UNSIGNED` is shown without the 1
    if declared == Some(Declared::Boolean) && !unsigned {
        col.mysql_len = Some(1);
    }
    // SMALLINT already holds 0..255 and INT 0..16777215, so an UNSIGNED
    // TINYINT or MEDIUMINT keeps its type
    if !unsigned || col.mysql_int_width.is_some() {
        return;
    }
    let (ty, width) = match col.ty {
        DataType::SmallInt => (DataType::Int, W::Small),
        DataType::Int => (DataType::BigInt, W::Int),
        // no signed integer type holds 18446744073709551615
        DataType::BigInt => {
            let ty = DataType::Numeric {
                precision: 20,
                scale: 0,
            };
            (ty, W::Big)
        }
        _ => return,
    };
    col.ty = ty;
    col.mysql_int_width = Some(width);
}
