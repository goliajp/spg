//! How much of its thread's stack a statement has used, so a statement that
//! nests too deeply errors as PostgreSQL's does (`stack depth limit
//! exceeded`) instead of aborting the process. Each nested call that writes
//! runs a whole statement inside the one that called it, with expression
//! contexts of its own, so the depth is measured from the outermost
//! statement on the thread, not from any one expression.

#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
std::thread_local! {
    /// The stack pointer where the thread's outermost statement began, 0 outside one.
    static BASE: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
    /// How many bytes below it a statement may use.
    static BUDGET: core::cell::Cell<usize> = const { core::cell::Cell::new(DEFAULT_BUDGET) };
}

/// For a thread whose host said nothing: within the 2 MiB a spawned thread gets.
const DEFAULT_BUDGET: usize = 1536 * 1024;

fn stack_ptr() -> usize {
    let probe = 0u8;
    core::ptr::addr_of!(probe) as usize
}

/// Called first thing on a thread with `stack` bytes of stack that runs
/// statements: whatever runs on it may use all but a margin of it, measured
/// from here, whichever path reaches the evaluator.
pub fn set_thread_stack(stack: usize) {
    #[cfg(feature = "std")]
    {
        BUDGET.with(|b| b.set(stack.saturating_sub(stack / 8).max(DEFAULT_BUDGET)));
        BASE.with(|b| b.set(stack_ptr()));
    }
    #[cfg(not(feature = "std"))]
    let _ = stack;
}

/// The thread's outermost statement, measured from here while it lives.
pub(crate) struct Statement {
    outermost: bool,
}

pub(crate) fn enter() -> Statement {
    #[cfg(feature = "std")]
    {
        let outermost = BASE.with(|b| b.get() == 0);
        if outermost {
            BASE.with(|b| b.set(stack_ptr()));
        }
        Statement { outermost }
    }
    #[cfg(not(feature = "std"))]
    Statement { outermost: false }
}

impl Drop for Statement {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        if self.outermost {
            BASE.with(|b| b.set(0));
        }
    }
}

/// Whether the running statement has used more of the stack than it may.
#[inline(never)]
pub(crate) fn exceeded() -> bool {
    #[cfg(feature = "std")]
    {
        let base = BASE.with(core::cell::Cell::get);
        base != 0 && base.saturating_sub(stack_ptr()) > BUDGET.with(core::cell::Cell::get)
    }
    #[cfg(not(feature = "std"))]
    false
}

/// Refuse another recursive analysis phase when the statement's stack is full.
pub(crate) fn check() -> Result<(), crate::eval::EvalError> {
    if exceeded() {
        return Err(crate::eval::EvalError::StackDepthExceeded);
    }
    Ok(())
}
