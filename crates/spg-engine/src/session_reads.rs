//! What a statement read of its MySQL session: user variables (`@v`),
//! `LAST_INSERT_ID()`, `ROW_COUNT()` and `CONNECTION_ID()`. None of them is
//! in its text, so a host that logs statements as text records the values
//! with the statement, and recovery, which runs it in a session that may
//! not have them, answers each read with the value it had.

#[cfg(feature = "std")]
mod imp {
    extern crate std;

    use alloc::collections::BTreeMap;
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    use spg_storage::Value;

    /// By what was read; `None` for what the statement has set itself,
    /// which every later read of it answers.
    type Values = BTreeMap<String, Option<Value<'static>>>;

    #[derive(Default)]
    struct Reads {
        values: Values,
        replayed: bool,
    }

    std::thread_local! {
        static READS: RefCell<Reads> = const {
            RefCell::new(Reads { values: BTreeMap::new(), replayed: false })
        };
        static PENDING: RefCell<Option<Values>> = const { RefCell::new(None) };
    }

    pub(crate) fn read(name: &str, live: impl FnOnce() -> Value<'static>) -> Value<'static> {
        let (seen, replayed) = READS.with(|r| {
            let r = r.borrow();
            (r.values.get(name).cloned(), r.replayed)
        });
        match seen {
            Some(Some(v)) if replayed => v,
            None if !replayed => {
                let v = live();
                READS.with(|r| {
                    let mut r = r.borrow_mut();
                    r.values.insert(String::from(name), Some(v.clone()));
                });
                v
            }
            _ => live(),
        }
    }

    pub(crate) fn set(name: &str) {
        READS.with(|r| {
            let Reads { values, replayed } = &mut *r.borrow_mut();
            if *replayed {
                values.insert(String::from(name), None);
            } else {
                values.entry(String::from(name)).or_insert(None);
            }
        });
    }

    pub(crate) fn begin() {
        let pending = PENDING.with(|p| p.borrow_mut().take());
        READS.with(|r| {
            let mut r = r.borrow_mut();
            r.replayed = pending.is_some();
            r.values = pending.unwrap_or_default();
        });
    }

    /// Forget what was read, unless it is being replayed.
    pub(crate) fn renew() {
        READS.with(|r| {
            let mut r = r.borrow_mut();
            if !r.replayed {
                r.values.clear();
            }
        });
    }

    /// What the running statement has read of its session, for
    /// [`replay_session_reads`]; `None` when it read nothing.
    #[must_use]
    pub fn statement_session_reads() -> Option<Vec<u8>> {
        READS.with(|r| {
            let r = r.borrow();
            let read = (r.values.iter()).filter_map(|(k, v)| Some((k.as_str(), v.as_ref()?)));
            let read: Vec<_> = read.collect();
            (!read.is_empty() && !r.replayed)
                .then(|| spg_storage::keyed_redo::encode_named_values(&read))
        })
    }

    /// Give the next statement replayed on this thread what it read of
    /// its session when it first ran; nothing, with no bytes.
    ///
    /// # Errors
    /// Bytes [`statement_session_reads`] did not write.
    pub fn replay_session_reads(read: &[u8]) -> Result<(), spg_storage::StorageError> {
        let read = decoded(read)?;
        PENDING.with(|p| *p.borrow_mut() = read);
        Ok(())
    }

    fn decoded(read: &[u8]) -> Result<Option<Values>, spg_storage::StorageError> {
        if read.is_empty() {
            return Ok(None);
        }
        let values = spg_storage::keyed_redo::decode_named_values(read)?;
        Ok(Some(
            values.into_iter().map(|(k, v)| (k, Some(v))).collect(),
        ))
    }

    struct RestoreReads {
        pending: Option<Values>,
        active: Reads,
    }

    impl Drop for RestoreReads {
        fn drop(&mut self) {
            PENDING.with(|p| *p.borrow_mut() = self.pending.take());
            READS.with(|r| *r.borrow_mut() = core::mem::take(&mut self.active));
        }
    }

    /// Replay a statement with its recorded reads even without a statement clock.
    ///
    /// # Errors
    /// Bytes [`statement_session_reads`] did not write.
    pub fn with_replayed_session_reads<R>(
        read: &[u8],
        run: impl FnOnce() -> R,
    ) -> Result<R, spg_storage::StorageError> {
        let read = decoded(read)?;
        let active = Reads {
            replayed: read.is_some(),
            values: read.clone().unwrap_or_default(),
        };
        let _restore = RestoreReads {
            pending: PENDING.with(|p| p.replace(read)),
            active: READS.with(|r| r.replace(active)),
        };
        Ok(run())
    }

    #[cfg(test)]
    #[test]
    fn a_failed_clockless_replay_releases_the_recorded_reads() {
        let payload = spg_storage::keyed_redo::encode_named_values(&[("@v", &Value::Int(1))]);
        let result = with_replayed_session_reads(&payload, || {
            assert_eq!(read("@v", || Value::Int(2)), Value::Int(1));
            Err::<(), _>("statement failed")
        });
        assert_eq!(result.unwrap(), Err("statement failed"));
        assert_eq!(read("@v", || Value::Int(2)), Value::Int(2));
    }
}

#[cfg(not(feature = "std"))]
mod imp {
    use alloc::vec::Vec;

    use spg_storage::Value;

    pub(crate) fn read(_name: &str, live: impl FnOnce() -> Value<'static>) -> Value<'static> {
        live()
    }

    pub(crate) fn set(_name: &str) {}

    pub(crate) fn begin() {}

    pub(crate) fn renew() {}

    #[must_use]
    pub fn statement_session_reads() -> Option<Vec<u8>> {
        None
    }

    pub fn replay_session_reads(_read: &[u8]) -> Result<(), spg_storage::StorageError> {
        Ok(())
    }

    pub fn with_replayed_session_reads<R>(
        _read: &[u8],
        run: impl FnOnce() -> R,
    ) -> Result<R, spg_storage::StorageError> {
        Ok(run())
    }
}

pub(crate) use imp::{begin, read, renew, set};
pub use imp::{replay_session_reads, statement_session_reads, with_replayed_session_reads};

/// Each name a read goes by; a user variable's is its own, with the `@`.
pub(crate) const LAST_INSERT_ID: &str = "last_insert_id";
pub(crate) const ROW_COUNT: &str = "row_count";
pub(crate) const CONNECTION_ID: &str = "connection_id";
