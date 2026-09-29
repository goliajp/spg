//! Column numbers (PostgreSQL's `attnum`).
//!
//! A table holds its live columns by position. PostgreSQL numbers columns
//! once and never again: a dropped column keeps its number, and a
//! placeholder row for it stays in `pg_attribute`. So a table records the
//! columns it dropped, and a live column's number is the next one no
//! dropped column holds. Columns are only ever added last, so that is the
//! number PostgreSQL gave it.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{DataType, TableSchema};

/// A column `DROP COLUMN` removed: its number, and what the placeholder
/// row still reports of it (its type's storage and its collation).
#[derive(Debug, Clone, PartialEq)]
pub struct DroppedColumn {
    pub attnum: u16,
    pub ty: DataType,
    pub collation_name: Option<String>,
}

impl TableSchema {
    /// The live columns' numbers, in column order.
    pub fn attnums(&self) -> Vec<i16> {
        let mut dropped: Vec<u16> = self.dropped_columns.iter().map(|d| d.attnum).collect();
        dropped.sort_unstable();
        let mut out = Vec::with_capacity(self.columns.len());
        let mut n: u16 = 0;
        let mut skip = dropped.iter().peekable();
        while out.len() < self.columns.len() {
            n += 1;
            while skip.next_if(|d| **d < n).is_some() {}
            if skip.next_if_eq(&&n).is_none() {
                out.push(i16::try_from(n).expect("≤ 32k columns"));
            }
        }
        out
    }

    /// The number of the live column at `pos`.
    pub fn attnum_of(&self, pos: usize) -> i16 {
        self.attnums()[pos]
    }

    /// PostgreSQL's `relnatts`: the highest number given, dropped
    /// columns included.
    pub fn natts(&self) -> i16 {
        let live = self.attnums().last().copied().unwrap_or(0);
        let dropped = self
            .dropped_columns
            .iter()
            .map(|d| d.attnum)
            .max()
            .unwrap_or(0);
        live.max(i16::try_from(dropped).expect("≤ 32k columns"))
    }
}
