//! Whose the session's notice queues are while a statement runs.
//!
//! They belong to the outermost run of a statement a host sent. A statement
//! run inside it only adds at the end. The queues are taken and put back
//! whole, never cut at a remembered length: something in between may have
//! made them shorter.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Engine, Notice, NoticeSeverity};

/// What was queued before the run, a parser's notices.
pub(crate) type QueuedBefore = (Vec<Notice>, Vec<(NoticeSeverity, String)>);

impl Engine {
    /// A host sends a statement: what the one before it left is not its own.
    pub(super) fn drop_notices(&mut self) {
        let sess = self.sess_mut();
        sess.pending_notices.clear();
        sess.waited_notices.clear();
        sess.notice_pass = None;
    }

    /// A run of a statement begins; whether it is the outermost one, for
    /// [`Self::end_notice_pass`]. What an earlier run that had to wait raised
    /// is dropped: this one raises it again.
    pub(super) fn begin_notice_pass(&mut self) -> bool {
        if self.sess().notice_pass.is_some() {
            return false;
        }
        let raised = core::mem::take(&mut *self.eval_notices.lock());
        let sess = self.sess_mut();
        sess.notice_pass = Some((core::mem::take(&mut sess.pending_notices), raised));
        sess.waited_notices.clear();
        true
    }

    /// The run ends. One that `waits` runs again or is given up in
    /// [`Self::abort_after_failed_wait`]: its notices are set aside until then.
    pub(super) fn end_notice_pass(&mut self, outermost: bool, waits: bool) {
        if !outermost {
            return;
        }
        if waits {
            let raised = core::mem::take(&mut *self.eval_notices.lock());
            self.queue_raised(raised);
            let sess = self.sess_mut();
            sess.waited_notices = core::mem::take(&mut sess.pending_notices);
        }
        let sess = self.sess_mut();
        if let Some((mut pending, mut raised)) = sess.notice_pass.take() {
            pending.append(&mut sess.pending_notices);
            sess.pending_notices = pending;
            let mut queue = self.eval_notices.lock();
            raised.append(&mut queue);
            *queue = raised;
        }
    }

    /// `f`, and the notices it queued, which are not sent.
    pub(crate) fn notices_of<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> (R, Vec<Notice>) {
        let before = core::mem::take(&mut self.sess_mut().pending_notices);
        let out = f(self);
        let queue = &mut self.sess_mut().pending_notices;
        (out, core::mem::replace(queue, before))
    }
}
