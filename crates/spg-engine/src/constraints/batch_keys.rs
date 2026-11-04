//! The keys an INSERT batch has claimed so far under one uniqueness rule.
//! A key of one integer, the usual primary key, is held as its number;
//! any other key as its encoded text. The two never meet: only a key of
//! one integer encodes to the text an integer gives, so two keys are equal
//! here exactly when their encodings are.

use crate::aggregate;
use alloc::string::String;
use spg_storage::Value;

pub(super) struct BatchKeys {
    ints: hashbrown::HashSet<(u8, i64)>,
    texts: hashbrown::HashSet<String>,
}

impl BatchKeys {
    pub(super) fn with_capacity(n: usize) -> Self {
        Self {
            ints: hashbrown::HashSet::with_capacity(n),
            texts: hashbrown::HashSet::new(),
        }
    }

    /// Whether `key` was not claimed before; it is claimed from now on.
    pub(super) fn insert(&mut self, key: &[Value<'static>]) -> bool {
        // the tag keeps an int 5 apart from a bigint 5, as the encoding does
        match key {
            [Value::SmallInt(n)] => self.ints.insert((0, i64::from(*n))),
            [Value::Int(n)] => self.ints.insert((1, i64::from(*n))),
            [Value::BigInt(n)] => self.ints.insert((2, *n)),
            _ => self.texts.insert(aggregate::encode_key(key)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BatchKeys, Value};
    use alloc::borrow::Cow;
    use alloc::vec;

    #[test]
    fn equal_exactly_when_the_encodings_are() {
        let keys = [
            vec![Value::Int(5)],
            vec![Value::BigInt(5)],
            vec![Value::SmallInt(5)],
            vec![Value::Text(Cow::Borrowed("5"))],
            vec![Value::Int(5), Value::Int(6)],
            vec![Value::Int(-5)],
        ];
        for a in &keys {
            for b in &keys {
                let mut seen = BatchKeys::with_capacity(2);
                seen.insert(a);
                let same = crate::aggregate::encode_key(a) == crate::aggregate::encode_key(b);
                assert_eq!(!seen.insert(b), same, "{a:?} {b:?}");
            }
        }
    }
}
