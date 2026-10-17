//! The built-in table functions that read the server's own metadata:
//! keywords, settings, time zones, and the logical-decoding directories and
//! configuration file SPG does not have, which list nothing.

use alloc::vec::Vec;

use spg_storage::{Row, Value};

use crate::Engine;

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
            "pg_timezone_names" => crate::system_catalog::synth_pg_timezone_names(self).1,
            _ => return None,
        })
    }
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
