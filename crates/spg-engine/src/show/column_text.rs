//! A column as SHOW CREATE TABLE, SHOW COLUMNS and
//! `information_schema.columns` describe it in a MySQL session.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Value};

use super::{mysql_int_base_name, render_data_type};
use crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION as DEFAULT;

mod defaults;

pub(crate) use defaults::{Default, default};

use defaults::now;

/// A name in backquotes, one in it doubled.
pub(crate) fn name(s: &str) -> String {
    alloc::format!("`{}`", s.replace('`', "``"))
}

fn quoted(s: &str) -> String {
    alloc::format!("'{}'", s.replace('\'', "''"))
}

/// A comment or a string default, as a statement would write it.
fn escaped(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

pub(super) fn comment(s: Option<&String>, lead: &str) -> String {
    s.map_or_else(String::new, |c| alloc::format!("{lead}{}", escaped(c)))
}

fn members(kind: &str, all: &[String]) -> String {
    let all: Vec<String> = all.iter().map(|m| quoted(m)).collect();
    alloc::format!("{kind}({})", all.join(","))
}

/// The digits a ZEROFILL integer column of a type shows when it says none.
fn int_digits(base: &str) -> u8 {
    match base {
        "tinyint" => 3,
        "smallint" => 5,
        "mediumint" => 8,
        "bigint" => 20,
        _ => 10,
    }
}

/// The digits a ZEROFILL column pads its values to.
pub(crate) fn zerofill_width(col: &ColumnSchema) -> Option<u8> {
    let written = col.mysql.as_ref()?.zerofill?;
    if let Some(base) = mysql_int_base_name(col.ty, col.mysql_int_width) {
        return Some(if written > 0 {
            written
        } else {
            int_digits(base)
        });
    }
    Some(match (col.ty, col.mysql_float_md) {
        (DataType::Numeric { precision, scale }, _) => {
            u8::try_from(precision + u16::from(scale > 0)).unwrap_or(u8::MAX)
        }
        (_, Some((m, _))) => m,
        (DataType::Real, None) => 12,
        _ => 22,
    })
}

/// How a ZEROFILL column's values read: padded to its width, a
/// `FLOAT(m,d)` at its `d` places.
pub(crate) fn zerofill(col: &ColumnSchema) -> Option<spg_storage::MysqlZerofill> {
    Some(spg_storage::MysqlZerofill {
        width: zerofill_width(col)?,
        places: col.mysql_float_md.map(|(_, d)| d),
    })
}

/// The type as MySQL 9.7 writes it: `int unsigned`, `tinyint(1)`,
/// `datetime(3)`, `enum('a','b')`, `mediumtext`, `int(5) unsigned zerofill`.
pub(crate) fn mysql_type(col: &ColumnSchema) -> String {
    if let Some(all) = &col.inline_enum_variants {
        return members("enum", all);
    }
    if let Some(all) = &col.inline_set_variants {
        return members("set", all);
    }
    let mut out = bare_type(col);
    if col.is_unsigned {
        out.push_str(" unsigned");
    }
    if col.mysql.as_ref().is_some_and(|m| m.zerofill.is_some()) {
        out.push_str(" zerofill");
    }
    out
}

fn bare_type(col: &ColumnSchema) -> String {
    let zerofill = || zerofill_width(col).map(|n| alloc::format!("({n})"));
    if let Some(base) = mysql_int_base_name(col.ty, col.mysql_int_width) {
        // an integer has a width only to be padded to, and BOOLEAN's `tinyint(1)`
        let width = zerofill().or_else(|| col.is_mysql_boolean().then(|| "(1)".into()));
        return alloc::format!("{base}{}", width.unwrap_or_default());
    }
    let fsp = |base: &str| match col.mysql_fsp {
        Some(n) if n > 0 => alloc::format!("{base}({n})"),
        _ => base.to_string(),
    };
    let digits = |base: &str| match col.mysql_float_md {
        Some((m, d)) => alloc::format!("{base}({m},{d})"),
        None => base.to_string(),
    };
    let size = (col.mysql.as_ref()).and_then(|m| m.size);
    let size = size.map_or("", spg_sql::mysql_column::MysqlLobSize::prefix);
    match col.ty {
        DataType::Float => digits("double"),
        DataType::Real => digits("float"),
        DataType::Text => alloc::format!("{size}text"),
        DataType::Varchar(n) => alloc::format!("varchar({n})"),
        DataType::Char(n) => alloc::format!("char({n})"),
        DataType::Bool => "tinyint(1)".into(),
        DataType::Numeric { precision, scale } => alloc::format!("decimal({precision},{scale})"),
        DataType::Timestamp | DataType::Timestamptz if col.mysql_declared_timestamp => {
            fsp("timestamp")
        }
        DataType::Timestamp | DataType::Timestamptz => fsp("datetime"),
        DataType::Time => fsp("time"),
        DataType::Bytes => {
            (col.mysql_binary).map_or_else(|| alloc::format!("{size}blob"), |b| b.type_name())
        }
        DataType::Json | DataType::Jsonb => "json".into(),
        DataType::Bit(n) => alloc::format!("bit({n})"),
        // a type MySQL has no name for keeps SPG's own
        other => render_data_type(other).to_ascii_lowercase(),
    }
}

/// A value as the column shows it.
pub(crate) fn shown(v: &Value<'static>, col: &ColumnSchema) -> String {
    let text = match v {
        Value::Bool(b) => String::from(if *b { "1" } else { "0" }),
        Value::Timestamp(_) | Value::Time(_) => fractional(v, col.mysql_fsp.unwrap_or(0)),
        Value::ZeroTimestamp => crate::zero_dates::text_fsp(v, col.mysql_fsp.unwrap_or(0)),
        Value::Float(x) if col.mysql_float_md.is_some() => fixed(*x, col),
        Value::Real(x) if col.mysql_float_md.is_some() => fixed(f64::from(*x), col),
        v => crate::eval::value_to_text(v),
    };
    match zerofill_width(col) {
        Some(n) => alloc::format!("{text:0>width$}", width = usize::from(n)),
        None => text,
    }
}

fn fixed(x: f64, col: &ColumnSchema) -> String {
    let places = col.mysql_float_md.map_or(0, |(_, d)| usize::from(d));
    alloc::format!("{x:.places$}")
}

pub(crate) fn fractional(v: &Value<'_>, fsp: u8) -> String {
    let text = crate::eval::value_to_text(v);
    let (whole, frac) = text.split_once('.').unwrap_or((&text, ""));
    if fsp == 0 {
        return whole.into();
    }
    alloc::format!("{whole}.{frac:0<width$}", width = usize::from(fsp))
}

/// The EXTRA column: `auto_increment`, `DEFAULT_GENERATED on update
/// CURRENT_TIMESTAMP`, `VIRTUAL GENERATED INVISIBLE`.
pub(crate) fn extra(col: &ColumnSchema) -> String {
    extra_parts(
        col,
        matches!(default(col), Default::Now(_) | Default::Expr(_)),
    )
}

/// SHOW COLUMNS of a temporary table, which the data dictionary does not
/// hold, leaves the default out and writes the word NULL for nothing.
pub(super) fn temporary_extra(col: &ColumnSchema) -> String {
    match extra_parts(col, false) {
        none if none.is_empty() => "NULL".into(),
        some => some,
    }
}

fn extra_parts(col: &ColumnSchema, default_generated: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    let said = col.mysql.as_deref();
    if col.auto_increment {
        parts.push("auto_increment".into());
    }
    if col.generated_stored_expr.is_some() {
        let is_virtual = said.is_some_and(|m| m.is_virtual);
        parts.push(
            if is_virtual {
                "VIRTUAL GENERATED"
            } else {
                "STORED GENERATED"
            }
            .into(),
        );
    }
    if default_generated {
        parts.push("DEFAULT_GENERATED".into());
    }
    if col.on_update_runtime.is_some() {
        parts.push(alloc::format!("on update {}", now(col)));
    }
    if said.is_some_and(|m| m.invisible) {
        parts.push("INVISIBLE".into());
    }
    parts.join(" ")
}

/// The generation expression; none for a column that has one to write.
pub(crate) fn generation(col: &ColumnSchema, cols: &[ColumnSchema]) -> Option<String> {
    let text = col.generated_stored_expr.as_deref()?;
    Some(match spg_sql::parser::parse_expression(text) {
        Ok(e) => crate::mysql_expr_text::render(&e, cols),
        Err(_) => text.into(),
    })
}

/// The character set and collation a string column is written with in a
/// table whose collation is `table`.
fn charset(col: &ColumnSchema, table: &str) -> String {
    if !crate::system_catalog::mysql_is_character_type(col) {
        return String::new();
    }
    let own = col.mysql.as_ref().is_some_and(|m| m.own_charset);
    let collation = crate::system_catalog::mysql_collation_name(col);
    let set = crate::mysql_decl::charset_of(collation);
    let mut out = String::new();
    if own || collation != table {
        out.push_str(&alloc::format!(" CHARACTER SET {set}"));
    }
    let default = crate::collate::charset_default_collation(set) == Some(collation);
    if own || !default || (collation == DEFAULT && table != DEFAULT) {
        out.push_str(&alloc::format!(" COLLATE {collation}"));
    }
    out
}

/// The column's line of SHOW CREATE TABLE.
pub(super) fn definition(col: &ColumnSchema, cols: &[ColumnSchema], table: &str) -> String {
    let mut out = alloc::format!(
        "  {} {}{}",
        name(&col.name),
        mysql_type(col),
        charset(col, table)
    );
    let said = col.mysql.as_deref();
    let generated = generation(col, cols);
    if let Some(e) = &generated {
        let kind = if said.is_some_and(|m| m.is_virtual) {
            "VIRTUAL"
        } else {
            "STORED"
        };
        out.push_str(&alloc::format!(" GENERATED ALWAYS AS ({e}) {kind}"));
    }
    // TIMESTAMP is the one type MySQL writes a nullable column's NULL of
    if !col.nullable {
        out.push_str(" NOT NULL");
    } else if col.mysql_declared_timestamp {
        out.push_str(" NULL");
    }
    let lob = col.ty == DataType::Text && col.mysql_members().is_none()
        || (col.ty == DataType::Bytes && col.mysql_binary.is_none());
    match default(col) {
        Default::Now(t) | Default::Constant(t, _) => out.push_str(&alloc::format!(" DEFAULT {t}")),
        Default::Expr(t) => out.push_str(&alloc::format!(" DEFAULT ({t})")),
        Default::None
            if col.nullable
                && !said.is_some_and(|m| m.no_default)
                && !lob
                && generated.is_none()
                && !col.auto_increment =>
        {
            out.push_str(" DEFAULT NULL");
        }
        Default::None => {}
    }
    if col.auto_increment {
        out.push_str(" AUTO_INCREMENT");
    }
    if col.on_update_runtime.is_some() {
        out.push_str(&alloc::format!(" ON UPDATE {}", now(col)));
    }
    if said.is_some_and(|m| m.invisible) {
        out.push_str(" /*!80023 INVISIBLE */");
    }
    out.push_str(&comment(said.and_then(|m| m.comment.as_ref()), " COMMENT "));
    out
}
