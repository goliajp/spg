//! The built-in table functions that read the server's own metadata:
//! keywords, settings, time zones, and the logical-decoding directories and
//! configuration file SPG does not have, which list nothing.

use alloc::vec::Vec;

use spg_storage::{Row, Value};

use crate::{Engine, EngineError};

impl Engine {
    /// `name`'s rows, or `None` for another function.
    pub(crate) fn meta_table_fn_rows(&self, name: &str) -> Option<Vec<Row<'static>>> {
        Some(match name {
            "pg_get_keywords" => crate::pg_keywords::entries()
                .map(|(word, code, bare)| {
                    let label = if bare {
                        "can be bare label"
                    } else {
                        "requires AS"
                    };
                    Row::new(alloc::vec![
                        Value::text(word),
                        Value::Char1(u8::try_from(code).unwrap_or(b'R')),
                        Value::Bool(bare),
                        Value::text(crate::pg_keywords::category(code)),
                        Value::text(label),
                    ])
                })
                .collect(),
            "pg_ls_logicalmapdir" | "pg_ls_logicalsnapdir" | "pg_show_all_file_settings" => {
                Vec::new()
            }
            "pg_show_all_settings" => crate::system_catalog::synth_pg_settings(self).1,
            name if let Some(rows) = self.mirror_fn_rows(name) => rows,
            "pg_timezone_names" => crate::system_catalog::synth_pg_timezone_names(self).1,
            "pg_hba_file_rules" => crate::hba_rules::rows(),
            "pg_config" => crate::pg_config_fn::rows(),
            name if let Some(rows) = crate::system_catalog::available_extensions::rows(name) => {
                rows
            }
            "pg_control_system"
            | "pg_control_checkpoint"
            | "pg_control_init"
            | "pg_control_recovery" => alloc::vec![self.control_row(name)],
            _ => return None,
        })
    }
}

/// The WAL functions that take an argument; `None` for another function.
pub(crate) fn wal_table_fn_rows(
    name: &str,
    arg: Option<&Value<'static>>,
) -> Option<Result<Vec<Row<'static>>, EngineError>> {
    let refused = |sqlstate: &'static str, message: alloc::string::String| EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed(sqlstate),
        message,
    };
    let text = || match arg {
        Some(Value::Text(s)) => alloc::string::String::from(s.as_ref()),
        _ => alloc::string::String::new(),
    };
    Some(match (name, arg) {
        ("pg_ls_replslotdir", None | Some(Value::Null)) => Ok(Vec::new()),
        // a record of NULLs, which a target list reads as NULL
        (_, None | Some(Value::Null)) if crate::table_fn_shape::strict_record(name) => {
            Ok(alloc::vec![Row::new(alloc::vec![Value::Null, Value::Null])])
        }
        ("pg_walfile_name_offset", Some(v)) => match crate::wal_names::lsn_of(v) {
            Some(lsn) => Ok(alloc::vec![Row::new(alloc::vec![
                Value::text(crate::wal_names::file_name(lsn)),
                Value::Int(i32::try_from(lsn % crate::wal_names::SEGMENT).unwrap_or(0)),
            ])]),
            None => Err(lsn_refused(&text())),
        },
        ("pg_split_walfile_name", Some(_)) => match crate::wal_names::split(&text()) {
            Some((segment, timeline)) => Ok(alloc::vec![Row::new(alloc::vec![
                Value::numeric(i128::from(segment), 0),
                Value::BigInt(i64::try_from(timeline).unwrap_or(0)),
            ])]),
            None => Err(refused(
                "22023",
                alloc::format!("invalid WAL file name \"{}\"", text()),
            )),
        },
        // SPG keeps no replication slots
        ("pg_ls_replslotdir", Some(_)) => Err(refused(
            "42704",
            alloc::format!("replication slot \"{}\" does not exist", text()),
        )),
        _ => return None,
    })
}

/// An argument that is no LSN, refused as its input function refuses it.
pub(crate) fn lsn_refused(text: &str) -> EngineError {
    EngineError::Eval(crate::eval::EvalError::TypeMismatch {
        detail: alloc::format!("invalid input syntax for type pg_lsn: \"{text}\""),
    })
}

/// The items of an array written as text, `{a,b}`, as a text array holds
/// them.
pub(crate) fn braced_items(text: &str) -> Vec<Option<alloc::string::String>> {
    let body = text.trim();
    let inner = body
        .strip_prefix('{')
        .and_then(|b| b.strip_suffix('}'))
        .unwrap_or(body);
    let item = |p: &str| Some(alloc::string::String::from(p.trim()));
    inner
        .split(',')
        .filter(|p| !p.trim().is_empty())
        .map(item)
        .collect()
}
