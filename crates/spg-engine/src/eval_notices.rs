//! The notices expressions raise while a statement runs, held for a host
//! that streams rows: PostgreSQL sends each ahead of the row it was raised
//! for, and the host may hold this while the engine is borrowed mutably.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::{Engine, Notice, NoticeSeverity};

pub(crate) type Raised = Arc<crate::sync::Lock<Vec<(NoticeSeverity, String)>>>;

pub(crate) fn parse_notice(message: String) -> (NoticeSeverity, String) {
    let severity = if spg_sql::parser::is_timestamp_precision_warning(&message) {
        NoticeSeverity::Warning
    } else {
        NoticeSeverity::Notice
    };
    (severity, message)
}

/// A handle on the notices a statement raises, filtered as the session's
/// `client_min_messages` filters them.
#[derive(Clone, Debug)]
pub struct EvalNotices {
    raised: Raised,
    notice: bool,
    warning: bool,
}

impl EvalNotices {
    /// The notices raised since the last take that reach the client.
    #[must_use]
    pub fn take(&self) -> Vec<Notice> {
        let reaches = |s: &NoticeSeverity| match s {
            NoticeSeverity::Notice => self.notice,
            NoticeSeverity::Warning => self.warning,
            NoticeSeverity::Info => true,
        };
        let raised = core::mem::take(&mut *self.raised.lock());
        let notice = |(severity, message)| Notice {
            severity,
            message,
            position: None,
        };
        raised
            .into_iter()
            .filter(|(s, _)| reaches(s))
            .map(notice)
            .collect()
    }
}

impl Engine {
    /// The handle a host streaming this statement's rows takes before it runs.
    #[must_use]
    pub fn streamed_notices(&self) -> EvalNotices {
        EvalNotices {
            raised: Arc::clone(&self.eval_notices),
            notice: self.notice_severity_reaches_client(NoticeSeverity::Notice),
            warning: self.notice_severity_reaches_client(NoticeSeverity::Warning),
        }
    }
}
