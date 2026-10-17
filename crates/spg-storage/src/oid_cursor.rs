//! Where a catalog's OID counter stands, for `pg_control_checkpoint`.

use crate::{Catalog, NEW_OID_FLOOR};

impl Catalog {
    /// The OID the next object created will be given.
    #[must_use]
    pub fn next_oid(&self) -> u32 {
        self.next_oid.max(NEW_OID_FLOOR)
    }
}
