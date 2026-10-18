//! The publications an image from before catalog FILE_VERSION 125 kept in
//! the snapshot envelope's trailer: `[u16 n]`, then per publication `[u16
//! len][name][u8 scope]`, scope 0 all tables, 1 the tables listed and 2
//! all tables but those listed, a list being `[u16 n]([u16 len][key] × n)`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::PublicationDef;

use crate::EngineError;

fn corrupt() -> EngineError {
    EngineError::Unsupported(String::from("publications restore: malformed trailer"))
}

struct Reader<'a> {
    buf: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn bytes(&mut self, n: usize) -> Result<&[u8], EngineError> {
        let out = self.buf.get(self.at..self.at + n).ok_or_else(corrupt)?;
        self.at += n;
        Ok(out)
    }

    fn u16(&mut self) -> Result<usize, EngineError> {
        let b = self.bytes(2)?;
        Ok(usize::from(u16::from_le_bytes([b[0], b[1]])))
    }

    fn str(&mut self) -> Result<String, EngineError> {
        let n = self.u16()?;
        let b = self.bytes(n)?;
        core::str::from_utf8(b)
            .map(String::from)
            .map_err(|_| corrupt())
    }

    fn list(&mut self) -> Result<Vec<String>, EngineError> {
        (0..self.u16()?).map(|_| self.str()).collect()
    }
}

pub(crate) fn read(buf: &[u8]) -> Result<Vec<PublicationDef>, EngineError> {
    let mut r = Reader { buf, at: 0 };
    let mut out = Vec::new();
    for _ in 0..r.u16()? {
        let mut def = PublicationDef::new(r.str()?);
        match r.bytes(1)?[0] {
            0 => def.all_tables = true,
            1 => {
                def.tables = r
                    .list()?
                    .into_iter()
                    .map(|table| spg_storage::PublishedTable {
                        table,
                        columns: None,
                        filter: None,
                    })
                    .collect();
            }
            2 => {
                def.all_tables = true;
                def.except = r.list()?;
            }
            _ => return Err(corrupt()),
        }
        out.push(def);
    }
    if r.at != buf.len() {
        return Err(corrupt());
    }
    Ok(out)
}
