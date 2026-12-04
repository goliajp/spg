//! What a parameter's value must be, and what it reads back as: a boolean
//! parameter takes PostgreSQL's spellings and reads `on` / `off`, an
//! enumerated one its values and their other spellings and reads the value
//! they stand for, as SHOW and pg_settings show it on PostgreSQL 18.6.

use alloc::string::String;
use alloc::vec::Vec;

use crate::EngineError;

mod table;

/// Refuse a value PostgreSQL refuses for a parameter whose kind SPG knows:
/// every boolean and enumerated one, the memory sizes and durations it
/// reads, DateStyle and extra_float_digits. Any other name is accepted,
/// so pg_dump preambles and unknown settings still load.
pub(crate) fn validate(name: &str, value: &str) -> Result<(), EngineError> {
    settled(name, value)?;
    let key = name.to_ascii_lowercase();
    let bad = || {
        EngineError::Unsupported(alloc::format!(
            "invalid value for parameter \"{name}\": \"{value}\""
        ))
    };
    // Split a `<number><unit>` GUC value into its numeric head + unit tail.
    let split_unit = |s: &str| -> (String, String) {
        let st = s.trim();
        let cut = st
            .find(|c: char| c.is_ascii_alphabetic())
            .unwrap_or(st.len());
        (
            String::from(st[..cut].trim()),
            st[cut..].trim().to_ascii_lowercase(),
        )
    };
    let (num, unit) = split_unit(value);
    let is_size =
        num.parse::<f64>().is_ok() && matches!(unit.as_str(), "" | "b" | "kb" | "mb" | "gb" | "tb");
    let is_duration = num.parse::<i64>().is_ok()
        && matches!(unit.as_str(), "" | "us" | "ms" | "s" | "min" | "h" | "d");
    match key.as_str() {
        "work_mem"
        | "maintenance_work_mem"
        | "shared_buffers"
        | "temp_buffers"
        | "effective_cache_size"
        | "wal_buffers" => {
            if !is_size {
                return Err(bad());
            }
        }
        "statement_timeout" | "lock_timeout" | "idle_in_transaction_session_timeout" => {
            if !is_duration {
                return Err(bad());
            }
        }
        // PG's own text, with the parameter's canonical spelling
        "datestyle" => {
            if crate::session::parse_datestyle_parts(value, crate::eval::RenderStyle::default())
                .is_none()
            {
                return Err(EngineError::Unsupported(alloc::format!(
                    "invalid value for parameter \"DateStyle\": \"{value}\""
                )));
            }
        }
        "extra_float_digits" => match value.trim().parse::<i64>() {
            Ok(n) if (-15..=3).contains(&n) => {}
            Ok(n) => {
                return Err(EngineError::Unsupported(alloc::format!(
                    "{n} is outside the valid range for parameter \
                         \"extra_float_digits\" (-15 .. 3)"
                )));
            }
            Err(_) => return Err(bad()),
        },
        // each name a tablespace, of which SPG has PostgreSQL's two; an empty
        // one stands for the database's default
        "temp_tablespaces" => {
            let names = crate::acl::schema_gate::path::entries(value);
            let named = |n: &String| !matches!(n.as_str(), "" | "pg_default" | "pg_global");
            if let Some(n) = names.iter().find(|n| named(n)) {
                return Err(EngineError::Raised {
                    sqlstate: "42704".into(),
                    message: alloc::format!("tablespace \"{n}\" does not exist"),
                });
            }
        }
        _ => {}
    }
    Ok(())
}

/// [`validate`] for a value kept for later sessions (`ALTER ROLE | DATABASE
/// … SET`): a name it looks up and does not find is not refused but
/// answered with the notice returned, as PostgreSQL does there.
pub(crate) fn validate_stored(name: &str, value: &str) -> Result<Option<String>, EngineError> {
    match validate(name, value) {
        Err(EngineError::Raised { sqlstate, message }) if sqlstate == "42704" => Ok(Some(message)),
        other => other.map(|()| None),
    }
}

/// The value `value` stands for in parameter `name`, as SHOW reads it, or
/// PostgreSQL's refusal; `None` for a parameter neither boolean nor
/// enumerated.
pub(crate) fn settled(name: &str, value: &str) -> Result<Option<String>, EngineError> {
    let key = name.to_ascii_lowercase();
    if table::BOOLS.contains(&key.as_str()) {
        return match parse_bool(value) {
            Some(b) => Ok(Some(String::from(if b { "on" } else { "off" }))),
            None => Err(EngineError::Raised {
                sqlstate: "22023".into(),
                message: alloc::format!("parameter \"{key}\" requires a Boolean value"),
            }),
        };
    }
    let Some((canon, values, others)) = enum_entry(&key) else {
        return Ok(None);
    };
    let lower = value.to_ascii_lowercase();
    // another spelling first: `on` is wal_compression's `pglz`
    let other = others
        .iter()
        .find(|(o, _)| *o == lower)
        .map(|(_, v)| String::from(*v));
    let found = other.or_else(|| {
        let own = values.iter().find(|v| v.eq_ignore_ascii_case(value));
        own.map(|v| String::from(*v))
    });
    match found {
        Some(v) => Ok(Some(v)),
        None => Err(EngineError::Hinted {
            hint: alloc::format!("HINT:  Available values: {}.", values.join(", ")),
            inner: alloc::boxed::Box::new(EngineError::Unsupported(alloc::format!(
                "invalid value for parameter \"{canon}\": \"{value}\""
            ))),
        }),
    }
}

type EnumEntry = (
    &'static str,
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

fn enum_entry(key: &str) -> Option<&'static EnumEntry> {
    table::ENUMS
        .iter()
        .find(|(n, ..)| n.eq_ignore_ascii_case(key))
}

/// `pg_settings.enumvals` of parameter `name`.
pub(crate) fn enumvals(name: &str) -> spg_storage::Value<'static> {
    match enum_entry(name) {
        Some((_, values, _)) => spg_storage::Value::TextArray(
            values
                .iter()
                .map(|v| Some(String::from(*v)))
                .collect::<Vec<_>>(),
        ),
        None => spg_storage::Value::Null,
    }
}

/// PostgreSQL's boolean spellings: any leading part of `true`, `false`,
/// `yes` or `no`, two letters at least of `on` or `off`, `1` or `0`, in
/// any case.
pub(crate) fn parse_bool(value: &str) -> Option<bool> {
    let v = value.to_ascii_lowercase();
    let starts = |word: &str, min: usize| v.len() >= min && word.starts_with(v.as_str());
    if starts("true", 1) || starts("yes", 1) || starts("on", 2) || v == "1" {
        return Some(true);
    }
    if starts("false", 1) || starts("no", 1) || starts("off", 2) || v == "0" {
        return Some(false);
    }
    None
}

/// RESET of `name`, refused where PostgreSQL refuses it: the transaction's
/// own characteristics and the random seed have no value to return to, and
/// is_superuser is never set.
pub(crate) fn refuse_reset(name: &str) -> Option<EngineError> {
    let key = name.to_ascii_lowercase();
    let (sqlstate, what) = match key.as_str() {
        "transaction_isolation" | "transaction_read_only" | "transaction_deferrable" | "seed" => {
            ("0A000", "cannot be reset")
        }
        "is_superuser" => ("55P02", "cannot be changed"),
        _ => return None,
    };
    Some(EngineError::Raised {
        sqlstate: sqlstate.into(),
        message: alloc::format!("parameter \"{key}\" {what}"),
    })
}
