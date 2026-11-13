//! The name of the datadir's own database: the one every connection
//! reaches that does not name a database `CREATE DATABASE` made. Unnamed
//! until the server is told one or the first write names it, and then a
//! connection asking for any other unknown name is refused. In the image
//! from FILE_VERSION 136: an older image has none.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str};
use crate::{Catalog, StorageError};

impl Catalog {
    /// The datadir's own database's name, once it has one.
    pub fn home_database(&self) -> Option<&str> {
        self.home_database.as_deref()
    }

    /// Name the datadir's own database; a name it already has stays.
    pub fn name_home_database(&mut self, name: &str) -> bool {
        if self.home_database.is_some() {
            return false;
        }
        self.home_database = Some(String::from(name));
        true
    }

    /// The datadir's own database under the name `new`, with what is
    /// recorded under its old name.
    pub fn rename_home_database(&mut self, new: &str) {
        if let Some(old) = self.home_database.replace(String::from(new)) {
            self.move_database_attachments(&old, new);
        }
    }

    /// A name another connection committed first stays; one this
    /// transaction gave is kept only when the committed side has none
    /// or still has the one this transaction began with.
    pub(crate) fn merge_home_database(&mut self, base: &Catalog, start: &Catalog) {
        let first_named_elsewhere = start.home_database.is_none() && base.home_database.is_some();
        if self.home_database == start.home_database || first_named_elsewhere {
            self.home_database.clone_from(&base.home_database);
        }
    }

    /// `[u8 has] [str name]`.
    pub(crate) fn write_home_database(&self, out: &mut Vec<u8>) {
        out.push(u8::from(self.home_database.is_some()));
        if let Some(name) = &self.home_database {
            write_str(out, name);
        }
    }

    pub(crate) fn read_home_database(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        if cur.read_u8()? != 0 {
            self.home_database = Some(cur.read_str()?);
        }
        Ok(())
    }
}
