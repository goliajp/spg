//! MySQL's division and modulo by zero, as MySQL 9.7 answers them: NULL,
//! with a warning 1365 `Division by 0` when `sql_mode` has
//! `ERROR_FOR_DIVISION_BY_ZERO` (the default), except in an INSERT or
//! UPDATE under that mode and a strict one, where it is that error. INSERT
//! IGNORE answers NULL there too.
//! Which of the two holds is the statement's, kept per backend for the
//! expressions it evaluates.

#[cfg(feature = "std")]
extern crate std;

use spg_sql::ast::Statement;
use spg_storage::Value;

use crate::eval::EvalError;

#[cfg(feature = "std")]
std::thread_local! {
    static RAISES: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    static WARNED: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
    /// A MySQL statement is running, so a division by zero is MySQL's.
    static ACTIVE: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// The statement's `sql_mode` has `ERROR_FOR_DIVISION_BY_ZERO`, without
    /// which a division by zero warns nothing.
    static WARNS: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// An expression is evaluated only to learn its type: it warns nothing.
    static QUIET: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// While it lives, a division by zero answers as `stmt` makes it.
pub(crate) struct Entered(bool, bool, bool, crate::zero_dates::Taken);

impl Drop for Entered {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        {
            RAISES.with(|r| r.set(self.0));
            ACTIVE.with(|a| a.set(self.1));
            WARNS.with(|w| w.set(self.2));
            crate::zero_dates::leave(self.3);
        }
    }
}

/// Begin a MySQL statement: a division by zero raises, or answers NULL and
/// warns or not; `zeros` is how it takes a zero date.
fn begin(raises: bool, warns: bool, (mode, refuses): (Option<&str>, bool)) -> Entered {
    let zeros = crate::zero_dates::enter(mode, refuses);
    #[cfg(feature = "std")]
    return Entered(
        RAISES.with(|r| r.replace(raises)),
        ACTIVE.with(|a| a.replace(true)),
        WARNS.with(|w| w.replace(warns)),
        zeros,
    );
    #[cfg(not(feature = "std"))]
    {
        let _ = (raises, warns);
        Entered(false, false, false, zeros)
    }
}

/// Begin a MySQL trigger's body, whatever statement fires it: a division
/// by zero `raises`, or answers NULL and warns nothing; `mode` is its `sql_mode`.
pub(crate) fn enter_body(raises: bool, mode: Option<&str>) -> Entered {
    begin(raises, false, (mode, false))
}

/// Begin a read of `engine`'s session that does not pass through its
/// dispatch, when it speaks MySQL: nothing publishes a warning of it.
pub(crate) fn enter_read(engine: &crate::Engine) -> Option<Entered> {
    let s = engine.sess();
    let zeros = (engine.session_param("sql_mode"), s.reader.postgresql);
    (s.speaks_mysql && !active()).then(|| begin(false, false, zeros))
}

/// Whether a MySQL statement is running on this backend.
pub(crate) fn active() -> bool {
    #[cfg(feature = "std")]
    return ACTIVE.with(core::cell::Cell::get);
    #[cfg(not(feature = "std"))]
    false
}

/// Run `f`, which evaluates only to learn a type, warning nothing.
pub(crate) fn quietly<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(feature = "std")]
    {
        let was = QUIET.with(|q| q.replace(true));
        let out = f();
        QUIET.with(|q| q.set(was));
        out
    }
    #[cfg(not(feature = "std"))]
    f()
}

/// Whether an expression is being evaluated only to learn its type.
pub(crate) fn is_quiet() -> bool {
    #[cfg(feature = "std")]
    return QUIET.with(core::cell::Cell::get);
    #[cfg(not(feature = "std"))]
    false
}

/// A division or modulo by zero in MySQL: the error, or NULL with a warning.
pub(crate) fn answer() -> Result<Value<'static>, EvalError> {
    #[cfg(feature = "std")]
    {
        if RAISES.with(core::cell::Cell::get) {
            return Err(EvalError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("22012"),
                message: alloc::string::String::from("Division by 0"),
            });
        }
        if WARNS.with(core::cell::Cell::get) && !QUIET.with(core::cell::Cell::get) {
            WARNED.with(|w| w.set(w.get().saturating_add(1)));
        }
    }
    Ok(Value::Null)
}

/// Begin `stmt` of `engine`'s session, when it speaks MySQL.
pub(crate) fn enter_for(engine: &crate::Engine, stmt: &Statement) -> Option<Entered> {
    let s = engine.sess();
    if !s.speaks_mysql {
        return None;
    }
    let mode = engine.session_param("sql_mode");
    let writes = match stmt {
        Statement::Insert(i) => !i.mysql_ignore,
        Statement::Update(_) => true,
        _ => false,
    };
    let errs = mode.is_none_or(|m| {
        m.to_ascii_uppercase()
            .contains("ERROR_FOR_DIVISION_BY_ZERO")
    });
    let raises = writes && s.mysql_strict && errs;
    Some(begin(raises, errs, (mode, s.reader.postgresql)))
}

/// The statement's warnings for its divisions by zero, into its diagnostics.
pub(crate) fn publish(engine: &mut crate::Engine) {
    #[cfg(feature = "std")]
    for _ in 0..WARNED.with(|w| w.replace(0)) {
        engine
            .sess_mut()
            .mysql_stmt_warnings
            .push(crate::MysqlWarning {
                level: "Warning",
                code: 1365,
                message: alloc::string::String::from("Division by 0"),
            });
    }
    #[cfg(not(feature = "std"))]
    let _ = engine;
}
