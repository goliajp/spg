//! A crash in the same process, for recovery tests: the database is left
//! as a killed process leaves it, with no final checkpoint and its lock
//! file in place, but its background threads are stopped first. Left
//! running, a checkpoint the handle had queued went on writing the log
//! after the test opened the directory again, and two writers shared it.

use std::sync::atomic::Ordering;

use crate::Database;

impl Database {
    /// Stop this handle's background work and drop it as a crash would.
    #[doc(hidden)]
    pub fn simulate_crash(mut self) {
        if let Some(ctx) = self.persistence.as_mut() {
            if let Some(shutdown) = ctx.retention_shutdown.take() {
                shutdown.store(true, Ordering::SeqCst);
            }
            if let Some(handle) = ctx.retention_thread.take() {
                let _ = handle.join();
            }
            if let Some(shutdown) = ctx.flusher_shutdown.take() {
                shutdown.store(true, Ordering::SeqCst);
            }
            if let Some(handle) = ctx.flusher_thread.take() {
                let _ = handle.join();
            }
            // joins the worker once its job, if it has one, is done
            ctx.checkpoint_worker = None;
        }
        std::mem::forget(self);
    }
}
