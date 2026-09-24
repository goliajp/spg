//! 9.2.0 — WAL positions that never go backwards.
//!
//! A WAL position was a byte offset into the WAL file, and a checkpoint
//! cut the file back to zero bytes. Every holder of a position — a
//! follower or subscriber streaming the log, a follower reconnecting with
//! the offset it had applied, an incremental backup's `SINCE`,
//! `pg_current_wal_lsn()` — then held a number that meant something else
//! in the new file: a streaming follower read nothing until the new file
//! grew past its offset and then read from the middle of a record (the
//! follower stopped at `1 2 3` while its primary went on to `1 2 3 4 99`).
//!
//! A position is now a log sequence number, as PostgreSQL's LSN is: the
//! WAL file a checkpoint starts begins with an `ORIGIN` record naming the
//! LSN of its first byte after that record, which is where the previous
//! file ended. A file without one (every file before the first
//! checkpoint, and every file written before 9.2.0) starts at LSN 0, so
//! until a server checkpoints its positions are the byte offsets they
//! always were. The header is outside the LSN space: nothing streams it,
//! and no position points into it.
//!
//! The checkpoint replaces the file (rename) instead of truncating it, so
//! a reader holding the old file can finish reading it and then follow
//! into the new one without losing a byte — [`WalReader`].

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::ServerState;

/// 9.2.0 — the first record of a WAL file a checkpoint started: the LSN
/// the file's records begin at (`[u64 LE]`). Meaningful only as a
/// file's first record; recovery and every decoder skip it.
pub(crate) const WAL_V3_TYPE_ORIGIN: u8 = 0x0A;

/// The current WAL file's `base` (see [`WalFile`]), for readers that do
/// not hold the WAL mutex: a change means a checkpoint replaced the file.
/// Written with the mutex held.
pub(crate) static WAL_LSN_BASE: AtomicU64 = AtomicU64::new(0);

/// The WAL file the server appends to, and where its bytes sit in the
/// LSN space.
pub(crate) struct WalFile {
    file: File,
    /// LSN = file offset + `base` (wrapping: a file whose header is
    /// longer than its origin has a "negative" base).
    base: u64,
    header_len: u64,
}

impl std::ops::Deref for WalFile {
    type Target = File;
    fn deref(&self) -> &File {
        &self.file
    }
}

impl std::ops::DerefMut for WalFile {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.file
    }
}

impl WalFile {
    /// Open `path` for appending and read where it sits.
    pub(crate) fn open_append(path: &Path) -> std::io::Result<Self> {
        let (origin, header_len) = read_header(path)?;
        let file = std::fs::OpenOptions::new().append(true).open(path)?;
        let wal = Self {
            file,
            base: origin.wrapping_sub(header_len),
            header_len,
        };
        WAL_LSN_BASE.store(wal.base, Ordering::Release);
        Ok(wal)
    }

    /// The LSN of file offset `offset`.
    pub(crate) fn lsn_at(&self, offset: u64) -> u64 {
        offset.wrapping_add(self.base)
    }

    /// The file offset of `lsn`, which must lie in this file.
    pub(crate) fn offset_of(&self, lsn: u64) -> u64 {
        lsn.wrapping_sub(self.base)
    }

    /// The LSN this file's records begin at.
    pub(crate) fn origin(&self) -> u64 {
        self.lsn_at(self.header_len)
    }

    /// The LSN the file ends at.
    pub(crate) fn end_lsn(&self) -> std::io::Result<u64> {
        Ok(self.lsn_at(self.file.metadata()?.len()))
    }

    /// Replace the file at `path` with an empty one that starts at LSN
    /// `origin`: written beside it, synced, renamed over it, the
    /// directory synced. Readers holding the old file keep it.
    pub(crate) fn start_new_file(&mut self, path: &Path, origin: u64) -> std::io::Result<()> {
        let header = encode_origin(origin)?;
        let next = sibling(path, ".next");
        {
            let mut f = File::create(&next)?;
            f.write_all(&header)?;
            f.sync_all()?;
        }
        std::fs::rename(&next, path)?;
        if let Some(dir) = path.parent() {
            crate::fsync_dir(dir);
        }
        self.file = std::fs::OpenOptions::new().append(true).open(path)?;
        self.header_len = header.len() as u64;
        self.base = origin.wrapping_sub(self.header_len);
        WAL_LSN_BASE.store(self.base, Ordering::Release);
        Ok(())
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(ToOwned::to_owned).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

pub(crate) fn encode_origin(origin: u64) -> std::io::Result<Vec<u8>> {
    crate::wal::encode_wal_v3_record(WAL_V3_TYPE_ORIGIN, &origin.to_le_bytes())
}

/// The origin and header length of the WAL whose first bytes are `bytes`:
/// `(0, 0)` when it does not start with an `ORIGIN` record.
pub(crate) fn header_of(bytes: &[u8]) -> (u64, u64) {
    match crate::wal::next_record(bytes) {
        Ok(Some(rec)) if rec.tag == Some(WAL_V3_TYPE_ORIGIN) => {
            match <[u8; 8]>::try_from(rec.payload) {
                Ok(arr) => (u64::from_le_bytes(arr), rec.len as u64),
                Err(_) => (0, 0),
            }
        }
        _ => (0, 0),
    }
}

fn read_header(path: &Path) -> std::io::Result<(u64, u64)> {
    let mut f = File::open(path)?;
    let mut head = Vec::with_capacity(32);
    (&mut f).take(32).read_to_end(&mut head)?;
    Ok(header_of(&head))
}

/// Why a reader could not start at a position.
#[derive(Debug)]
pub(crate) enum OpenAt {
    /// The position is before the current file: a checkpoint removed the
    /// records after it.
    Removed {
        origin: u64,
    },
    /// The position is past the end of the log.
    Ahead {
        end: u64,
    },
    Io(std::io::Error),
}

impl From<std::io::Error> for OpenAt {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<OpenAt> for std::io::Error {
    fn from(e: OpenAt) -> Self {
        match e {
            OpenAt::Removed { origin } => std::io::Error::other(format!(
                "the WAL before LSN {origin} was removed by a checkpoint"
            )),
            OpenAt::Ahead { end } => {
                std::io::Error::other(format!("the position is past the end of the WAL ({end})"))
            }
            OpenAt::Io(e) => e,
        }
    }
}

/// Reads the WAL from an LSN on, following it into the next file when a
/// checkpoint replaces it.
pub(crate) struct WalReader {
    path: PathBuf,
    file: File,
    base: u64,
    lsn: u64,
}

impl WalReader {
    /// A reader at `lsn`, or at the current file's origin when `lsn` is
    /// `None`.
    pub(crate) fn open(state: &ServerState, lsn: Option<u64>) -> Result<Self, OpenAt> {
        let (Some(wal), Some(path)) = (state.wal.as_ref(), state.wal_path.as_ref()) else {
            return Err(OpenAt::Io(std::io::Error::other("no WAL configured")));
        };
        // Under the WAL mutex, so the file opened is the one `base` is for.
        let w = wal
            .lock()
            .map_err(|_| std::io::Error::other("wal mutex poisoned"))?;
        let origin = w.origin();
        let end = w.end_lsn()?;
        let lsn = lsn.unwrap_or(origin);
        if lsn < origin {
            return Err(OpenAt::Removed { origin });
        }
        if lsn > end {
            return Err(OpenAt::Ahead { end });
        }
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(w.offset_of(lsn)))?;
        Ok(Self {
            path: path.clone(),
            file,
            base: w.base,
            lsn,
        })
    }

    /// The LSN of the next byte `read` returns.
    pub(crate) fn lsn(&self) -> u64 {
        self.lsn
    }

    /// Read what the log holds past `lsn()`; 0 when nothing yet.
    pub(crate) fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        if n > 0 || WAL_LSN_BASE.load(Ordering::Acquire) == self.base {
            self.lsn += n as u64;
            return Ok(n);
        }
        // A checkpoint replaced the file. Its last writes happened before
        // the switch this thread just saw, so one more read drains them.
        let n = self.file.read(buf)?;
        if n > 0 {
            self.lsn += n as u64;
            return Ok(n);
        }
        let mut file = File::open(&self.path)?;
        let mut head = Vec::with_capacity(32);
        (&mut file).take(32).read_to_end(&mut head)?;
        let (origin, header_len) = header_of(&head);
        if origin != self.lsn {
            // Another checkpoint came and went before this reader looked:
            // the file in between is gone.
            return Err(OpenAt::Removed { origin }.into());
        }
        file.seek(SeekFrom::Start(header_len))?;
        self.file = file;
        self.base = origin.wrapping_sub(header_len);
        Ok(0)
    }
}
