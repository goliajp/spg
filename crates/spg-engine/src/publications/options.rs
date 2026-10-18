//! A publication's `WITH (…)` and `SET (…)` options.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::PublicationOption;
use spg_storage::{PublicationDef, PublishedActions};

use super::{detailed, raised};
use crate::EngineError;

/// The options a statement set; `None` leaves the publication's own.
#[derive(Default)]
pub(super) struct Options {
    publish: Option<PublishedActions>,
    via_root: Option<bool>,
    stored_generated: Option<bool>,
}

impl Options {
    pub(super) fn read(written: &[PublicationOption]) -> Result<Self, EngineError> {
        let mut out = Self::default();
        let mut seen: Vec<&str> = Vec::new();
        for o in written {
            if seen.contains(&o.name.as_str()) {
                return Err(EngineError::At {
                    token: o.at,
                    inner: Box::new(raised("42601", "conflicting or redundant options".into())),
                });
            }
            seen.push(&o.name);
            match o.name.as_str() {
                "publish" => out.publish = Some(publish(o.value.as_deref())?),
                "publish_via_partition_root" => out.via_root = Some(boolean(o)?),
                "publish_generated_columns" => {
                    let v = o.value.as_deref().unwrap_or("");
                    out.stored_generated = Some(match v.to_ascii_lowercase().as_str() {
                        "none" => false,
                        "stored" => true,
                        _ => {
                            return Err(detailed(
                                raised(
                                    "42601",
                                    alloc::format!(
                                        "invalid value for publication parameter \
                                         \"publish_generated_columns\": \"{v}\""
                                    ),
                                ),
                                "Valid values are \"none\" and \"stored\".",
                            ));
                        }
                    });
                }
                other => {
                    return Err(raised(
                        "42601",
                        alloc::format!("unrecognized publication parameter: \"{other}\""),
                    ));
                }
            }
        }
        Ok(out)
    }

    pub(super) fn apply(&self, def: &mut PublicationDef) {
        if let Some(p) = self.publish {
            def.publish = p;
        }
        if let Some(v) = self.via_root {
            def.via_root = v;
        }
        if let Some(g) = self.stored_generated {
            def.stored_generated = g;
        }
    }
}

/// `publish = 'insert, update'`: a list of identifiers, folded unless quoted.
fn publish(value: Option<&str>) -> Result<PublishedActions, EngineError> {
    let Some(value) = value else {
        return Err(raised("42601", "publish requires a parameter".into()));
    };
    let mut out = PublishedActions {
        insert: false,
        update: false,
        delete: false,
        truncate: false,
    };
    if value.trim().is_empty() {
        return Ok(out);
    }
    for item in value.split(',') {
        let item = item.trim();
        let word = match item.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
            Some(quoted) => String::from(quoted),
            None => item.to_ascii_lowercase(),
        };
        match word.as_str() {
            "insert" => out.insert = true,
            "update" => out.update = true,
            "delete" => out.delete = true,
            "truncate" => out.truncate = true,
            "" => {
                return Err(raised(
                    "42601",
                    "invalid list syntax in parameter \"publish\"".into(),
                ));
            }
            _ => {
                return Err(raised(
                    "42601",
                    alloc::format!(
                        "unrecognized value for publication option \"publish\": \"{word}\""
                    ),
                ));
            }
        }
    }
    Ok(out)
}

/// A Boolean option: bare is true; else true / false / on / off / 1 / 0.
fn boolean(o: &PublicationOption) -> Result<bool, EngineError> {
    match o.value.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("true" | "on" | "1") => Ok(true),
        Some("false" | "off" | "0") => Ok(false),
        Some(_) => Err(raised(
            "42601",
            alloc::format!("{} requires a Boolean value", o.name),
        )),
    }
}
