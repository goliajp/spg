//! A catalogued sequence and how `nextval` steps it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{AclItem, SequenceDataType, StorageError};

/// v7.17.0 — catalogued SEQUENCE. PG semantics: a counter object
/// returning monotonically increasing values via `nextval(name)`.
/// `last_value` is the most recent value handed out; `is_called`
/// is false until the first `nextval`/`setval`. Stored separately
/// from tables in the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceDef {
    pub name: String,
    /// Data type — narrows the i64 range. PG default BIGINT.
    pub data_type: SequenceDataType,
    pub start: i64,
    pub increment: i64,
    pub min_value: i64,
    pub max_value: i64,
    pub cache: i64,
    pub cycle: bool,
    /// `OWNED BY` target — `(table, column)` or NONE.
    pub owned_by: Option<(String, String)>,
    /// Most recently handed-out value. Meaningless when
    /// `is_called == false`; in that case the NEXT `nextval`
    /// will return `start`.
    pub last_value: i64,
    pub is_called: bool,
    /// v7.39 (read01 round 60) — the role that ran CREATE SEQUENCE. `None` = an
    /// image written before FILE_VERSION 66, which predates sequence owners.
    pub owner: Option<String>,
    /// v7.39 (read01 round 60) — explicit GRANTs on this sequence. A sequence's
    /// meaningful privileges are SELECT (`currval`), UPDATE (`setval`) and
    /// USAGE (`nextval`). `None` = never granted on: the owner holds all
    /// three.
    pub acl: Option<Vec<AclItem>>,
    /// `CREATE UNLOGGED SEQUENCE` (`pg_class.relpersistence` `u`).
    pub unlogged: bool,
}

impl SequenceDef {
    /// `nextval`: the value after the last one handed out, stepping by the
    /// increment and wrapping under CYCLE; `name` is what an error names.
    pub fn advance(&mut self, name: &str) -> Result<i64, StorageError> {
        // PG semantics: when !is_called (fresh sequence or
        // setval(_, false)), the next nextval returns the stored
        // `last_value`. When is_called, it advances by `increment`
        // and CYCLE-wraps on overflow.
        let candidate = if self.is_called {
            let next = self.last_value.checked_add(self.increment).ok_or_else(|| {
                StorageError::Corrupt(format!("sequence {name:?} arithmetic overflow"))
            })?;
            if self.increment > 0 {
                if next > self.max_value {
                    if self.cycle {
                        self.min_value
                    } else {
                        // v7.39 (round 220) — PG's 2200H wording, not a
                        // Corrupt-classed error.
                        return Err(StorageError::SequenceExhausted {
                            name: name.into(),
                            limit: self.max_value,
                            is_max: true,
                        });
                    }
                } else {
                    next
                }
            } else if next < self.min_value {
                if self.cycle {
                    self.max_value
                } else {
                    return Err(StorageError::SequenceExhausted {
                        name: name.into(),
                        limit: self.min_value,
                        is_max: false,
                    });
                }
            } else {
                next
            }
        } else {
            self.last_value
        };
        self.last_value = candidate;
        self.is_called = true;
        Ok(candidate)
    }

    /// `setval`; `name` is what an error names.
    pub fn set(&mut self, name: &str, value: i64, is_called: bool) -> Result<i64, StorageError> {
        // v7.39 (round 244) — PG refuses a value outside the sequence's
        // range (22003); SPG accepted it silently, leaving last_value out
        // of bounds.
        if value < self.min_value || value > self.max_value {
            return Err(StorageError::Unsupported(format!(
                "setval: value {value} is out of bounds for sequence \"{name}\" ({}..{})",
                self.min_value, self.max_value
            )));
        }
        self.last_value = value;
        self.is_called = is_called;
        Ok(value)
    }
}

impl crate::SequenceDataType {
    /// PG default min/max per AS clause.
    pub fn default_bounds(self, increment_positive: bool) -> (i64, i64) {
        match self {
            Self::SmallInt => {
                if increment_positive {
                    (1, i64::from(i16::MAX))
                } else {
                    (i64::from(i16::MIN), -1)
                }
            }
            Self::Int => {
                if increment_positive {
                    (1, i64::from(i32::MAX))
                } else {
                    (i64::from(i32::MIN), -1)
                }
            }
            Self::BigInt => {
                if increment_positive {
                    (1, i64::MAX)
                } else {
                    (i64::MIN, -1)
                }
            }
        }
    }
}
