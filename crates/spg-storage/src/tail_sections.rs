//! The sections a catalog image ends with from FILE_VERSION 135 on, in the
//! order they are written: each one is in an image whose version is at
//! least the one it came in with.

use alloc::vec::Vec;

use crate::codec::Cursor;
use crate::{Catalog, StorageError};

type Write = fn(&Catalog, &mut Vec<u8>);
type Read = fn(&mut Catalog, &mut Cursor<'_>) -> Result<(), StorageError>;

const SECTIONS: &[(u8, Write, Read)] = &[
    (
        135,
        Catalog::write_routine_config,
        Catalog::read_routine_config,
    ),
    (
        136,
        Catalog::write_home_database,
        Catalog::read_home_database,
    ),
    (141, Catalog::write_temp_slots, Catalog::read_temp_slots),
    (
        144,
        Catalog::write_domain_modifiers,
        Catalog::read_domain_modifiers,
    ),
    (144, Catalog::write_range_types, Catalog::read_range_types),
    (
        148,
        Catalog::write_range_subtypes,
        Catalog::read_range_subtypes,
    ),
    (
        149,
        Catalog::write_composite_collations,
        Catalog::read_composite_collations,
    ),
    (
        150,
        Catalog::write_index_part_prefixes,
        Catalog::read_index_part_prefixes,
    ),
    (
        152,
        Catalog::write_mysql_collations,
        Catalog::read_mysql_collations,
    ),
    (153, Catalog::write_field_ndims, Catalog::read_field_ndims),
    (
        154,
        Catalog::write_cluster_indexes,
        Catalog::read_cluster_indexes,
    ),
    (
        155,
        Catalog::write_body_releases,
        Catalog::read_body_releases,
    ),
    (156, Catalog::write_body_forms, Catalog::read_body_forms),
    (
        157,
        Catalog::write_field_typmods,
        Catalog::read_field_typmods,
    ),
    (158, Catalog::write_mysql_views, Catalog::read_mysql_views),
    (
        159,
        Catalog::write_mysql_triggers,
        Catalog::read_mysql_triggers,
    ),
];

impl Catalog {
    pub(crate) fn write_tail_sections(&self, version: u8, out: &mut Vec<u8>) {
        for (since, write, _) in SECTIONS {
            if version >= *since {
                write(self, out);
            }
        }
    }

    pub(crate) fn read_tail_sections(
        &mut self,
        version: u8,
        cur: &mut Cursor<'_>,
    ) -> Result<(), StorageError> {
        for (since, _, read) in SECTIONS {
            if version >= *since {
                read(self, cur)?;
            }
        }
        Ok(())
    }
}
