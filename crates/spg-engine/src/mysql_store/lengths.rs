//! The bytes a TINYTEXT, TEXT, MEDIUMTEXT or BLOB column holds, and the
//! `VARCHAR(0)`, `CHAR(0)` and `VARBINARY(0)` ones that hold none. A string
//! is cut between characters.

use alloc::string::String;

use spg_storage::{ColumnSchema, DataType, Value};

use super::Write;
use crate::EngineError;

fn limit(col: &ColumnSchema) -> Option<usize> {
    let said = col.mysql.as_ref()?;
    if said.empty {
        return Some(0);
    }
    usize::try_from(said.size?.limit()).ok()
}

/// The bytes of `s` that fit in `limit` of `col`'s character set.
fn fitting(s: &str, col: &ColumnSchema, limit: usize) -> usize {
    let set = crate::mysql_decl::charset_of(crate::system_catalog::mysql_collation_name(col));
    let width = |c: char| match crate::mysql_decl::char_bytes(set) {
        1 => 1,
        2 => 2,
        _ => c.len_utf8(),
    };
    let mut used = 0;
    let past = s.char_indices().find(|(_, c)| {
        used += width(*c);
        used > limit
    });
    past.map_or(s.len(), |(at, _)| at)
}

pub(super) fn held(
    v: Value<'static>,
    col: &ColumnSchema,
    w: &mut Write<'_>,
) -> Result<Value<'static>, EngineError> {
    let Some(limit) = limit(col) else {
        return Ok(v);
    };
    let (kept, spaces) = match &v {
        Value::Text(s) if s.len() > limit => {
            let at = fitting(s, col, limit);
            if at == s.len() {
                return Ok(v);
            }
            let spaces = s[at..].bytes().all(|b| b == b' ');
            (Value::text(String::from(&s[..at])), spaces)
        }
        Value::Bytes(b) if b.len() > limit => (Value::bytes(b[..limit].to_vec()), false),
        _ => return Ok(v),
    };
    let (name, row) = (&col.name, w.row);
    if !w.bend && !spaces {
        let message = alloc::format!("Data too long for column '{name}' at row {row}");
        return Err(EngineError::Unsupported(message));
    }
    // trailing spaces are cut with a note, or from a CHAR with nothing said
    if !(spaces && matches!(col.ty, DataType::Char(_))) {
        w.warnings.push(crate::MysqlWarning {
            level: if spaces { "Note" } else { "Warning" },
            code: 1265,
            message: alloc::format!("Data truncated for column '{name}' at row {row}"),
        });
    }
    Ok(kept)
}
