//! A value that many hold and few change: a clone shares it, and a write
//! copies it only while another holder has it. One never written allocates
//! nothing.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use core::ops::{Deref, DerefMut};

#[derive(Debug)]
pub(crate) enum Shared<T> {
    /// the default value
    Unwritten(T),
    Written(Arc<T>),
}

/// A session's settings, by name.
pub(crate) type Settings = Shared<BTreeMap<String, String>>;

impl<T: Default> Default for Shared<T> {
    fn default() -> Self {
        Self::Unwritten(T::default())
    }
}

impl<T> From<T> for Shared<T> {
    fn from(v: T) -> Self {
        Self::Written(Arc::new(v))
    }
}

impl<T: Default> Clone for Shared<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Unwritten(_) => Self::default(),
            Self::Written(v) => Self::Written(Arc::clone(v)),
        }
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        match self {
            Self::Unwritten(v) => v,
            Self::Written(v) => v,
        }
    }
}

impl<T: Clone + Default> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        if let Self::Unwritten(v) = self {
            *self = Self::Written(Arc::new(core::mem::take(v)));
        }
        match self {
            Self::Written(v) => Arc::make_mut(v),
            Self::Unwritten(_) => unreachable!("written just above"),
        }
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        let (a, b): (&T, &T) = (self, other);
        core::ptr::eq(a, b) || a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_leaves_the_other_holders_value() {
        let mut now = Settings::default();
        let empty = now.clone();
        now.insert("a".into(), "1".into());
        let mark = now.clone();
        assert!(now == mark && now != empty);
        now.insert("a".into(), "2".into());
        assert_eq!(mark.get("a").map(String::as_str), Some("1"));
        assert_eq!(now.get("a").map(String::as_str), Some("2"));
        assert!(empty.is_empty() && now != mark);
    }
}
