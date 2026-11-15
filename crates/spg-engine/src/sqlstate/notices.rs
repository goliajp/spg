//! The SQLSTATE a NOTICE or a WARNING carries, read from its message as an
//! error's is. PostgreSQL 18.6, measured: a notice is 00000 and a warning
//! 01000 unless the condition has a code of its own.

use crate::NoticeSeverity;

/// The SQLSTATE of the notice or warning `msg`.
#[must_use]
pub fn notice_sqlstate(severity: NoticeSeverity, msg: &str) -> &'static str {
    match severity {
        NoticeSeverity::Warning => warning_sqlstate(msg),
        NoticeSeverity::Notice | NoticeSeverity::Info => {
            if msg.contains("\" already exists, skipping") {
                already_exists(msg)
            } else if msg.starts_with("identifier \"") && msg.contains("\" will be truncated to \"")
            {
                "42622"
            } else {
                "00000"
            }
        }
    }
}

fn warning_sqlstate(msg: &str) -> &'static str {
    if msg.starts_with("there is already a transaction in progress") {
        "25001"
    } else if msg.ends_with("precision reduced to maximum allowed, 6") {
        "22023"
    } else if msg.starts_with("there is no transaction in progress")
        || msg.contains("can only be used in transaction blocks")
    {
        "25P01"
    } else if msg.starts_with("lowering statistics target") {
        "22023"
    } else if msg.starts_with("sequence \"") && msg.contains("\" only supports ") {
        "0LP01"
    } else if msg.contains("privileges were granted") {
        "01007"
    } else if msg.contains("privileges could be revoked") {
        "01006"
    } else if msg.starts_with("\"wal_level\" is insufficient") {
        "55000"
    } else if msg.starts_with("aggregate attribute \"") || msg.starts_with("operator attribute \"")
    {
        "42601"
    } else {
        "01000"
    }
}

/// `CREATE … IF NOT EXISTS` over what is there: the kind's duplicate code.
fn already_exists(msg: &str) -> &'static str {
    if msg.starts_with("relation \"") {
        "42P07"
    } else if msg.starts_with("schema \"") {
        "42P06"
    } else if msg.starts_with("column \"") {
        "42701"
    } else {
        "42710"
    }
}
