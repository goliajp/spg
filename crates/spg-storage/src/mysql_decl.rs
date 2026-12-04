//! What MySQL declared of a table's columns and of the table beside their
//! types, in the table's image appendix (FILE_VERSION 152+):
//! `[u16 count]([u16 col][u8 size][u8 flags][u8 zerofill][comment]) × count`,
//! then the table's collation and comment, each `[u8 present][str]`. An
//! older image has none, and its TEXT and BLOB columns have no cap.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::mysql_column::{MysqlColumn, MysqlLobSize, MysqlTableOptions};

use crate::codec::{Cursor, write_str_long, write_u16, write_u32};
use crate::{StorageError, TableSchema};

const SIZES: [MysqlLobSize; 4] = [
    MysqlLobSize::Tiny,
    MysqlLobSize::Plain,
    MysqlLobSize::Medium,
    MysqlLobSize::Long,
];
const INVISIBLE: u8 = 1;
const VIRTUAL: u8 = 2;
const ZEROFILL: u8 = 4;
const OWN_CHARSET: u8 = 8;
const EXPR_DEFAULT: u8 = 16;
const NO_DEFAULT: u8 = 32;
const EMPTY: u8 = 64;

fn write_text(text: Option<&str>, out: &mut Vec<u8>) {
    out.push(u8::from(text.is_some()));
    if let Some(s) = text {
        write_str_long(out, s);
    }
}

fn read_text(cur: &mut Cursor<'_>) -> Result<Option<String>, StorageError> {
    Ok(match cur.read_u8()? {
        0 => None,
        _ => Some(cur.read_str_long()?),
    })
}

pub(crate) fn write(schema: &TableSchema, out: &mut Vec<u8>) {
    let declared: Vec<(usize, &MysqlColumn)> = (schema.columns.iter().enumerate())
        .filter_map(|(i, c)| c.mysql.as_deref().map(|m| (i, m)))
        .collect();
    write_u16(
        out,
        u16::try_from(declared.len()).expect("≤ 65k columns/table"),
    );
    for (pos, m) in declared {
        write_u16(out, u16::try_from(pos).expect("≤ 65k columns/table"));
        let size = m.size.and_then(|s| SIZES.iter().position(|t| *t == s));
        out.push(size.map_or(0, |n| n as u8 + 1));
        out.push(
            u8::from(m.invisible) * INVISIBLE
                + u8::from(m.is_virtual) * VIRTUAL
                + u8::from(m.zerofill.is_some()) * ZEROFILL
                + u8::from(m.own_charset) * OWN_CHARSET
                + u8::from(m.expr_default) * EXPR_DEFAULT
                + u8::from(m.no_default) * NO_DEFAULT
                + u8::from(m.empty) * EMPTY,
        );
        out.push(m.zerofill.unwrap_or(0));
        write_text(m.comment.as_deref(), out);
    }
    let options = &schema.mysql_options;
    write_text(options.collation.as_deref(), out);
    write_text(options.comment.as_deref(), out);
}

pub(crate) fn read(cur: &mut Cursor<'_>, schema: &mut TableSchema) -> Result<(), StorageError> {
    for _ in 0..cur.read_u16()? {
        let pos = cur.read_u16()? as usize;
        let size = cur.read_u8()?;
        let flags = cur.read_u8()?;
        let width = cur.read_u8()?;
        let declared = MysqlColumn {
            size: SIZES.get(usize::from(size).wrapping_sub(1)).copied(),
            lob_len: None,
            charset: None,
            bin: false,
            expr_default: flags & EXPR_DEFAULT != 0,
            no_default: flags & NO_DEFAULT != 0,
            empty: flags & EMPTY != 0,
            says_null: false,
            own_charset: flags & OWN_CHARSET != 0,
            comment: read_text(cur)?,
            invisible: flags & INVISIBLE != 0,
            zerofill: (flags & ZEROFILL != 0).then_some(width),
            is_virtual: flags & VIRTUAL != 0,
            says_unsigned: false,
            says_width: false,
        };
        let Some(col) = schema.columns.get_mut(pos) else {
            return Err(StorageError::Corrupt(format!(
                "MySQL declaration of column {pos} of table {:?}",
                schema.name
            )));
        };
        col.mysql = Some(Box::new(declared));
    }
    schema.mysql_options = MysqlTableOptions {
        charset: None,
        collation: read_text(cur)?,
        comment: read_text(cur)?,
    };
    Ok(())
}

impl crate::Catalog {
    pub(crate) fn write_mysql_collations(&self, out: &mut Vec<u8>) {
        let all = &self.mysql_collations;
        write_u32(out, u32::try_from(all.len()).expect("≤ 4G databases"));
        for (name, collation) in all.iter() {
            write_str_long(out, name);
            write_str_long(out, collation);
        }
    }

    pub(crate) fn read_mysql_collations(
        &mut self,
        cur: &mut Cursor<'_>,
    ) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let name = cur.read_str_long()?;
            let collation = cur.read_str_long()?;
            self.mysql_collations.make_mut().insert(name, collation);
        }
        Ok(())
    }
}
