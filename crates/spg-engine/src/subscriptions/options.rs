//! A subscription's `WITH (…)` options, checked as PostgreSQL 18.6 checks
//! them. `connect`, `enabled` and `slot_name` take effect; `create_slot`
//! is accepted either way (there is no replication slot); `copy_data` must
//! be false when the subscription connects, a subscription starting where
//! its publisher is without copying the rows already there; every other
//! option is accepted at PostgreSQL's default and refused at any other
//! value, rather than accepted and ignored.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::PublicationOption;

use crate::EngineError;

/// What the options decide.
pub(super) struct Options {
    /// Whether the subscription connects now (`connect = false` does not).
    pub(super) connect: bool,
    pub(super) enabled: bool,
    /// `None` for `slot_name = NONE`.
    pub(super) slot_name: Option<String>,
    /// Whether PostgreSQL would copy the published tables' rows first:
    /// `copy_data` defaults to true unless `connect = false`.
    pub(super) copies: bool,
}

/// What a statement that would copy the published tables' existing rows
/// raises: SPG streams changes from the publisher's current position only.
pub(super) fn copy_refused(hint: &str) -> EngineError {
    hinted(
        raised(
            "0A000",
            "initial table copy (copy_data = true, the default) is not supported".into(),
        ),
        hint,
    )
}

pub(super) fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

pub(super) fn hinted(inner: EngineError, hint: &str) -> EngineError {
    EngineError::Hinted {
        hint: alloc::format!("HINT:  {hint}"),
        inner: Box::new(inner),
    }
}

/// A Boolean option: bare is true.
pub(super) fn boolean(o: &PublicationOption) -> Result<bool, EngineError> {
    match o.value.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("true" | "on" | "1" | "yes" | "t" | "y") => Ok(true),
        Some("false" | "off" | "0" | "no" | "f" | "n") => Ok(false),
        Some(_) => Err(raised(
            "42601",
            alloc::format!("{} requires a Boolean value", o.name),
        )),
    }
}

/// An option SPG does not implement, whose value is still checked: its
/// default passes, any other value is refused.
fn unsupported_unless(o: &PublicationOption, is_default: bool) -> Result<(), EngineError> {
    if is_default {
        return Ok(());
    }
    let value = o.value.as_deref().unwrap_or("true");
    Err(raised(
        "0A000",
        alloc::format!(
            "subscription parameter \"{}\" = {value} is not supported",
            o.name
        ),
    ))
}

pub(super) fn slot_name(value: &str) -> Result<Option<String>, EngineError> {
    if value == "none" {
        return Ok(None);
    }
    if value.is_empty() {
        return Err(raised(
            "42602",
            alloc::format!("replication slot name \"{value}\" is too short"),
        ));
    }
    if value.len() > 63 {
        return Err(raised(
            "42622",
            alloc::format!("replication slot name \"{value}\" is too long"),
        ));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(hinted(
            raised(
                "42602",
                alloc::format!("replication slot name \"{value}\" contains invalid character"),
            ),
            "Replication slot names may only contain lower case letters, numbers, and the \
             underscore character.",
        ));
    }
    Ok(Some(String::from(value)))
}

impl Options {
    pub(super) fn read(name: &str, written: &[PublicationOption]) -> Result<Self, EngineError> {
        let mut seen: Vec<&str> = Vec::new();
        let (mut connect, mut enabled, mut create_slot, mut copy_data) = (None, None, None, None);
        let mut slot = Some(String::from(name));
        for o in written {
            if seen.contains(&o.name.as_str()) {
                return Err(EngineError::At {
                    token: o.at,
                    inner: Box::new(raised("42601", "conflicting or redundant options".into())),
                });
            }
            seen.push(&o.name);
            let text = || o.value.clone().unwrap_or_default();
            match o.name.as_str() {
                "connect" => connect = Some(boolean(o)?),
                "enabled" => enabled = Some(boolean(o)?),
                "create_slot" => create_slot = Some(boolean(o)?),
                "copy_data" => copy_data = Some(boolean(o)?),
                "slot_name" => slot = slot_name(&text())?,
                "binary" | "two_phase" | "disable_on_error" | "run_as_owner" | "failover" => {
                    unsupported_unless(o, !boolean(o)?)?;
                }
                "password_required" => unsupported_unless(o, boolean(o)?)?,
                "streaming" => {
                    let parallel = text().eq_ignore_ascii_case("parallel");
                    let streams = if parallel { None } else { Some(boolean(o)) };
                    if let Some(Err(_)) = streams {
                        return Err(raised(
                            "42601",
                            "streaming requires a Boolean value or \"parallel\"".into(),
                        ));
                    }
                    unsupported_unless(o, parallel)?;
                }
                "origin" => {
                    let v = text().to_ascii_lowercase();
                    if v != "none" && v != "any" {
                        return Err(raised(
                            "22023",
                            alloc::format!("unrecognized origin value: \"{}\"", text()),
                        ));
                    }
                    unsupported_unless(o, v == "any")?;
                }
                "synchronous_commit" => {
                    let v = text().to_ascii_lowercase();
                    let off = matches!(v.as_str(), "off" | "false" | "no" | "0");
                    let known = off
                        || matches!(
                            v.as_str(),
                            "local" | "remote_write" | "remote_apply" | "on" | "true" | "yes" | "1"
                        );
                    if !known {
                        return Err(hinted(
                            raised(
                                "22023",
                                alloc::format!(
                                    "invalid value for parameter \"synchronous_commit\": \"{}\"",
                                    text()
                                ),
                            ),
                            "Available values: local, remote_write, remote_apply, on, off.",
                        ));
                    }
                    unsupported_unless(o, off)?;
                }
                other => {
                    return Err(raised(
                        "42601",
                        alloc::format!("unrecognized subscription parameter: \"{other}\""),
                    ));
                }
            }
        }
        let connect = connect.unwrap_or(true);
        if !connect {
            for (option, given) in [
                ("enabled", enabled),
                ("create_slot", create_slot),
                ("copy_data", copy_data),
            ] {
                if given == Some(true) {
                    return Err(raised(
                        "42601",
                        alloc::format!(
                            "connect = false and {option} = true are mutually exclusive options"
                        ),
                    ));
                }
            }
        }
        let enabled = enabled.unwrap_or(connect);
        if slot.is_none() {
            for (option, on) in [
                ("enabled", enabled),
                ("create_slot", create_slot.unwrap_or(connect)),
            ] {
                if on {
                    return Err(raised(
                        "42601",
                        alloc::format!(
                            "subscription with slot_name = NONE must also set {option} = false"
                        ),
                    ));
                }
            }
        }
        Ok(Self {
            connect,
            enabled,
            slot_name: slot,
            copies: connect && copy_data != Some(false),
        })
    }
}
