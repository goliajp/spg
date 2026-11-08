//! The background thread that writes checkpoints: one job at a time, a new
//! trigger taken only when the worker is idle, and a failure kept until the
//! next `wait` or `try_enqueue` reports it.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use spg_engine::EngineError;

#[derive(Debug)]
struct CheckpointState<J> {
    /// Set by the front when it has a job ready; cleared when the worker
    /// picks it up.
    pending: Option<J>,
    /// True while the worker is mid-execute. `pending.is_some() || inflight`
    /// defines "busy" for the trigger / wait predicate.
    inflight: bool,
    /// Sticky error from the worker's last failure. Cleared when surfaced.
    last_error: Option<EngineError>,
    /// Drop signal: the worker exits after the current job.
    shutdown: bool,
}

#[derive(Debug)]
pub(crate) struct CheckpointWorker<J> {
    state: Arc<(Mutex<CheckpointState<J>>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl<J: Send + 'static> CheckpointWorker<J> {
    pub(crate) fn spawn(run: fn(J) -> Result<(), EngineError>) -> Self {
        let state = Arc::new((
            Mutex::new(CheckpointState {
                pending: None,
                inflight: false,
                last_error: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let state_for_thread = Arc::clone(&state);
        let handle = thread::Builder::new()
            .name("spg-checkpoint".into())
            .spawn(move || worker_loop(&state_for_thread, run))
            .expect("spawn checkpoint worker");
        Self {
            state,
            handle: Some(handle),
        }
    }

    /// `Ok(true)` if the worker took the job, `Ok(false)` if one was
    /// already pending or in flight (the next trigger picks up newer
    /// state). A sticky error from an earlier run is returned first.
    pub(crate) fn try_enqueue(&self, job: J) -> Result<bool, EngineError> {
        let (lock, cond) = &*self.state;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.last_error.take() {
            return Err(e);
        }
        if g.pending.is_some() || g.inflight {
            return Ok(false);
        }
        g.pending = Some(job);
        cond.notify_one();
        Ok(true)
    }

    /// Block until the worker is idle; returns and clears any sticky error.
    pub(crate) fn wait(&self) -> Result<(), EngineError> {
        let (lock, cond) = &*self.state;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        while g.pending.is_some() || g.inflight {
            g = cond.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        match g.last_error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl<J> Drop for CheckpointWorker<J> {
    fn drop(&mut self) {
        {
            let (lock, cond) = &*self.state;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            g.shutdown = true;
            cond.notify_one();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// PostgreSQL's answer to a CHECKPOINT the checkpointer could not complete.
fn checkpoint_request_failed() -> EngineError {
    EngineError::Hinted {
        hint: String::from("HINT:  Consult recent messages in the server log for details."),
        inner: Box::new(EngineError::Raised {
            sqlstate: "XX000".into(),
            message: String::from("checkpoint request failed"),
        }),
    }
}

fn worker_loop<J>(
    state: &Arc<(Mutex<CheckpointState<J>>, Condvar)>,
    run: fn(J) -> Result<(), EngineError>,
) {
    let (lock, cond) = &**state;
    loop {
        let job = {
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            while g.pending.is_none() && !g.shutdown {
                g = cond.wait(g).unwrap_or_else(|e| e.into_inner());
            }
            // a pending job is still run on shutdown, so the final
            // checkpoint Drop asks for is durable before exit
            let Some(job) = g.pending.take() else {
                return;
            };
            g.inflight = true;
            job
        };
        // A panic fails this checkpoint as an error does, and the worker
        // stays up for the next; left in flight, every later CHECKPOINT
        // would wait forever. (A release build aborts on panic instead.)
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(job)))
            .unwrap_or_else(|_| Err(checkpoint_request_failed()));
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.inflight = false;
        if let Err(e) = result {
            g.last_error = Some(e);
        }
        cond.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::CheckpointWorker;
    use spg_engine::EngineError;

    fn panics_on_odd(n: u32) -> Result<(), EngineError> {
        assert!(n % 2 == 0, "checkpoint job {n} panicked");
        Ok(())
    }

    #[test]
    fn a_panicking_checkpoint_fails_the_request_and_the_worker_stays_up() {
        // on its own thread, so a CHECKPOINT that never returns fails the
        // test instead of hanging it
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let worker = CheckpointWorker::spawn(panics_on_odd);
            assert!(worker.try_enqueue(1).unwrap());
            let first = worker.wait().map_err(|e| e.to_string());
            // reported once; the next checkpoint runs on the same worker
            assert!(worker.try_enqueue(2).unwrap());
            tx.send((first, worker.wait().is_ok())).unwrap();
        });
        let (first, second_ok) = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("CHECKPOINT never returned");
        assert_eq!(
            first.unwrap_err(),
            "checkpoint request failed\nHINT:  Consult recent messages in the server log for details."
        );
        assert!(second_ok);
    }
}
