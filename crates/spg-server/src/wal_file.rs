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
use crate::replication::position;

pub(crate) mod followed;

/// 9.2.0 — the first record of a WAL file a checkpoint started: the LSN
/// the file's records begin at (`[u64 LE]`). Meaningful only as a
/// file's first record; recovery and every decoder skip it.
pub(crate) const WAL_V3_TYPE_ORIGIN: u8 = 0x0A;

/// The current WAL file's `base` (see [`WalFile`]), for readers that do
/// not hold the WAL mutex: a change means a checkpoint replaced the file.
/// Written with the mutex held.
pub(crate) static WAL_LSN_BASE: AtomicU64 = AtomicU64::new(0);

/// 9.2.0 — the LSN the current WAL file's records begin at, and the LSN
/// its records end at, for the same readers. The file itself runs on past
/// its end (see [`WalFile::append`]); a reader stops here.
pub(crate) static WAL_ORIGIN_LSN: AtomicU64 = AtomicU64::new(0);
pub(crate) static WAL_END_LSN: AtomicU64 = AtomicU64::new(0);

/// 9.2.0 — how far ahead of its records the WAL file is written with
/// zeros.
///
/// An fsync of a write that makes a file longer also commits the file's
/// new size, a journal commit of its own; an fsync of a write inside the
/// file does not. Measured on x86_64 Linux, ext4, 200-byte records: 2.5 ms per
/// write + fdatasync appending, 0.8 ms writing into a zero-filled file —
/// and the same two numbers were SPG's and PostgreSQL's cost of a commit
/// there (PostgreSQL zero-fills its WAL segments before use). Writing the
/// zeros once per this many bytes keeps the size change out of the
/// commits.
const PREALLOCATE_BYTES: u64 = 1 << 20;

/// The WAL file the server appends to, and where its bytes sit in the
/// LSN space.
pub(crate) struct WalFile {
    path: PathBuf,
    file: File,
    /// LSN = file offset + `base` (wrapping: a file whose header is
    /// longer than its origin has a "negative" base).
    base: u64,
    header_len: u64,
    /// Where the records end; the file is zeros from here to `allocated`.
    end: u64,
    allocated: u64,
    /// `(P0, L0)`: from LSN `L0` to the end, these are the bytes the
    /// followed primary's log has from `P0` on. Every way to change the log
    /// keeps that true or ends the pair, so the two never disagree about
    /// how much of the primary's log is here.
    followed: Option<(u64, u64)>,
}

impl WalFile {
    /// Open `path` to append to and read where it sits. Recovery has cut
    /// the file where its records end.
    pub(crate) fn open_append(path: &Path) -> std::io::Result<Self> {
        let (origin, header_len) = read_header(path)?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;
        let len = file.metadata()?.len();
        let mut wal = Self {
            path: path.to_path_buf(),
            file,
            base: origin.wrapping_sub(header_len),
            header_len,
            end: len,
            allocated: len,
            followed: None,
        };
        wal.take_up_pair()?;
        wal.publish();
        Ok(wal)
    }

    /// Tell the readers where this file sits and ends.
    fn publish(&self) {
        WAL_LSN_BASE.store(self.base, Ordering::Release);
        WAL_ORIGIN_LSN.store(self.origin(), Ordering::Release);
        WAL_END_LSN.store(self.end_lsn(), Ordering::Release);
    }

    /// The file, to sync or clone.
    pub(crate) fn file(&self) -> &File {
        &self.file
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

    /// The file offset the records end at.
    pub(crate) fn end_offset(&self) -> u64 {
        self.end
    }

    /// The LSN the records end at.
    pub(crate) fn end_lsn(&self) -> u64 {
        self.lsn_at(self.end)
    }

    /// Write `bytes` after the last record; the file offset they start at.
    /// Nothing is synced but the zeros a longer file needs. A failed
    /// write leaves the end where it was, so the next write lands over
    /// whatever part of it reached the file.
    pub(crate) fn append(&mut self, bytes: &[u8]) -> std::io::Result<u64> {
        self.end_followed()?;
        self.write(bytes)
    }

    fn write(&mut self, bytes: &[u8]) -> std::io::Result<u64> {
        use std::os::unix::fs::FileExt;
        let at = self.end;
        let need = at + bytes.len() as u64;
        if need > self.allocated {
            let to = need.div_ceil(PREALLOCATE_BYTES) * PREALLOCATE_BYTES;
            let zeros = vec![0u8; usize::try_from(to - self.allocated).unwrap_or(usize::MAX)];
            self.file.write_all_at(&zeros, self.allocated)?;
            self.file.sync_data()?;
            self.allocated = to;
        }
        self.file.write_all_at(bytes, at)?;
        self.end = need;
        WAL_END_LSN.store(self.end_lsn(), Ordering::Release);
        Ok(at)
    }

    /// Make the file hold exactly `records` (a follower starting over from
    /// its primary's snapshot: its log starts again with them).
    pub(crate) fn reset_to(&mut self, records: &[u8]) -> std::io::Result<()> {
        self.end_followed()?;
        self.file.set_len(0)?;
        self.end = 0;
        self.allocated = 0;
        self.base = 0;
        self.header_len = 0;
        self.publish();
        self.append(records)?;
        self.file.sync_data()
    }

    /// Take the records from file offset `offset` on out of the file (a
    /// failed fsync: they are not durable and must not come back at
    /// recovery).
    pub(crate) fn cut(&mut self, offset: u64) -> std::io::Result<()> {
        let base_cut = self.followed.filter(|(_, l0)| self.lsn_at(offset) < *l0);
        if let Some((p0, _)) = base_cut {
            position::write_applied(&self.path, p0)?;
        }
        self.file.set_len(offset)?;
        self.end = offset;
        self.allocated = offset;
        WAL_END_LSN.store(self.end_lsn(), Ordering::Release);
        if base_cut.is_some() {
            // until here the pair describes a log this long or longer
            self.file.sync_data()?;
            position::remove_pair(&self.path)?;
            self.followed = None;
        }
        Ok(())
    }

    /// Replace the file at `path` with an empty one that starts at LSN
    /// `origin`. Readers holding the old file keep it.
    pub(crate) fn start_new_file(&mut self, path: &Path, origin: u64) -> std::io::Result<()> {
        let next = NextFile::write(path, origin)?;
        self.end_followed()?;
        self.take_next_file(path, next)
    }

    /// Rename `next` over the file at `path`, and go on in it. An error
    /// leaves this log as it was.
    pub(crate) fn take_next_file(&mut self, path: &Path, next: NextFile) -> std::io::Result<()> {
        std::fs::rename(&next.path, path)?;
        if let Some(dir) = path.parent() {
            crate::fsync_dir(dir);
        }
        self.file = next.file;
        self.header_len = next.header_len;
        self.base = next.origin.wrapping_sub(self.header_len);
        self.end = self.header_len;
        self.allocated = self.header_len;
        self.publish();
        Ok(())
    }
}

/// The file a checkpoint puts in the log's place: beside it, synced.
pub(crate) struct NextFile {
    path: PathBuf,
    file: File,
    header_len: u64,
    origin: u64,
}

impl NextFile {
    pub(crate) fn write(wal_path: &Path, origin: u64) -> std::io::Result<Self> {
        let header = encode_origin(origin)?;
        let path = sibling(wal_path, ".next");
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        file.write_all(&header)?;
        file.sync_all()?;
        let header_len = header.len() as u64;
        Ok(Self {
            path,
            file,
            header_len,
            origin,
        })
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
        let end = w.end_lsn();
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

    /// Read what the log holds past `lsn()`; 0 when nothing yet. Never
    /// past where the records end: the file runs on in zeros (see
    /// [`WalFile::append`]).
    pub(crate) fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let (base, end) = loop {
            let base = WAL_LSN_BASE.load(Ordering::Acquire);
            let end = WAL_END_LSN.load(Ordering::Acquire);
            let origin = WAL_ORIGIN_LSN.load(Ordering::Acquire);
            if WAL_LSN_BASE.load(Ordering::Acquire) != base {
                continue; // a checkpoint between the loads
            }
            // In the file this reader holds, records end at `end` — or,
            // once a checkpoint has replaced it, where the new file begins.
            break (base, if base == self.base { end } else { origin });
        };
        let room = usize::try_from(end.saturating_sub(self.lsn)).unwrap_or(usize::MAX);
        if room > 0 {
            let want = buf.len().min(room);
            let n = self.file.read(&mut buf[..want])?;
            self.lsn += n as u64;
            return Ok(n);
        }
        if base == self.base {
            return Ok(0);
        }
        // The old file is read to its end; follow into the new one.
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
