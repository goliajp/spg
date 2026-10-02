//! Extended statistics objects (`CREATE STATISTICS`). One lives in a schema
//! and is keyed like a relation; it names its table by key and its columns
//! by name, and goes when the table or one of those columns does.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u16, write_u32};
use crate::{Catalog, OidClass, StorageError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatisticsExtDef {
    pub name: String,
    pub table: String,
    /// PostgreSQL's single-letter kinds in its order: `d` ndistinct, `f`
    /// dependencies, `m` mcv.
    pub kinds: Vec<String>,
    pub columns: Vec<String>,
    /// `None` for an object from an image before FILE_VERSION 114: its
    /// table's owner.
    pub owner: Option<String>,
    /// `None` is the default target.
    pub stattarget: Option<i16>,
}

impl Catalog {
    #[must_use]
    pub fn statistics_ext(&self) -> &[StatisticsExtDef] {
        &self.statistics_ext
    }

    #[must_use]
    pub fn statistics_ext_def(&self, key: &str) -> Option<&StatisticsExtDef> {
        self.statistics_ext.iter().find(|s| s.name == key)
    }

    pub fn statistics_ext_mut(&mut self, key: &str) -> Option<&mut StatisticsExtDef> {
        self.statistics_ext
            .make_mut()
            .iter_mut()
            .find(|s| s.name == key)
    }

    /// False when the key is taken.
    pub fn create_statistics_ext(&mut self, def: StatisticsExtDef) -> bool {
        if self.statistics_ext_def(&def.name).is_some() {
            return false;
        }
        self.assign_oid(OidClass::StatisticsExt, &def.name);
        self.statistics_ext.make_mut().push(def);
        true
    }

    pub fn drop_statistics_ext(&mut self, key: &str) -> bool {
        let before = self.statistics_ext.len();
        self.statistics_ext.make_mut().retain(|s| s.name != key);
        let gone = before != self.statistics_ext.len();
        if gone {
            self.forget_oid(OidClass::StatisticsExt, key);
        }
        gone
    }

    /// False when `old` is absent or `new` taken.
    pub fn rekey_statistics_ext(&mut self, old: &str, new: &str) -> bool {
        if self.statistics_ext_def(new).is_some() {
            return false;
        }
        let Some(def) = self.statistics_ext_mut(old) else {
            return false;
        };
        def.name = String::from(new);
        self.move_oid(OidClass::StatisticsExt, old, new);
        true
    }

    /// Drop the objects on `table`, or only those naming `column` of it.
    pub fn drop_statistics_on(&mut self, table: &str, column: Option<&str>) {
        let gone: Vec<String> = self
            .statistics_ext
            .iter()
            .filter(|s| s.table == table && column.is_none_or(|c| s.columns.iter().any(|x| x == c)))
            .map(|s| s.name.clone())
            .collect();
        for key in gone {
            self.drop_statistics_ext(&key);
        }
    }

    pub fn rename_statistics_column(&mut self, table: &str, old: &str, new: &str) {
        let named = |s: &StatisticsExtDef| s.table == table && s.columns.iter().any(|c| c == old);
        if !self.statistics_ext.iter().any(named) {
            return;
        }
        for s in self
            .statistics_ext
            .make_mut()
            .iter_mut()
            .filter(|s| s.table == table)
        {
            for c in s.columns.iter_mut().filter(|c| *c == old) {
                *c = String::from(new);
            }
        }
    }

    pub(crate) fn rename_statistics_table(&mut self, old: &str, new: &str) {
        if !self.statistics_ext.iter().any(|s| s.table == old) {
            return;
        }
        for s in self
            .statistics_ext
            .make_mut()
            .iter_mut()
            .filter(|s| s.table == old)
        {
            s.table = String::from(new);
        }
    }

    /// Layout: `[u32 count]`, then per object `[str name][str table][u16 n]
    /// ([str kind] × n)[u16 m]([str column] × m)`, and from FILE_VERSION 114
    /// `[u8 has owner]([str owner])[u8 has target]([u16 target])`.
    pub(crate) fn write_statistics_ext(&self, out: &mut Vec<u8>) {
        let len = u32::try_from(self.statistics_ext.len()).expect("≤ 4G statistics objects");
        write_u32(out, len);
        for st in self.statistics_ext.iter() {
            write_str(out, &st.name);
            write_str(out, &st.table);
            write_u16(out, u16::try_from(st.kinds.len()).expect("≤ 65k kinds"));
            for k in &st.kinds {
                write_str(out, k);
            }
            write_u16(out, u16::try_from(st.columns.len()).expect("≤ 65k columns"));
            for c in &st.columns {
                write_str(out, c);
            }
            match &st.owner {
                Some(o) => {
                    out.push(1);
                    write_str(out, o);
                }
                None => out.push(0),
            }
            match st.stattarget {
                Some(t) => {
                    out.push(1);
                    write_u16(out, t.cast_unsigned());
                }
                None => out.push(0),
            }
        }
    }

    pub(crate) fn read_statistics_ext(
        &mut self,
        cur: &mut Cursor,
        version: u8,
    ) -> Result<(), StorageError> {
        let list = self.statistics_ext.make_mut();
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str()?;
            let table = cur.read_str()?;
            let kinds = (0..cur.read_u16()?)
                .map(|_| cur.read_str())
                .collect::<Result<_, _>>()?;
            let columns = (0..cur.read_u16()?)
                .map(|_| cur.read_str())
                .collect::<Result<_, _>>()?;
            let (owner, stattarget) = if version >= 114 {
                let owner = match cur.read_u8()? {
                    0 => None,
                    _ => Some(cur.read_str()?),
                };
                let target = match cur.read_u8()? {
                    0 => None,
                    _ => Some(cur.read_u16()?.cast_signed()),
                };
                (owner, target)
            } else {
                (None, None)
            };
            list.push(StatisticsExtDef {
                name,
                table,
                kinds,
                columns,
                owner,
                stattarget,
            });
        }
        Ok(())
    }
}
