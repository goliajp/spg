//! A follower's log is its primary's from some place on: the pair of the two
//! places, and every way it begins and ends.

use std::path::Path;

use super::WalFile;
use crate::replication::position;

impl WalFile {
    /// Take up the pair beside the log. One that lies outside this log is
    /// another log's, or this one's before it lost its end, and would be
    /// believed once the log is long enough. It goes, and with it the
    /// position, which counts what this log does not hold.
    pub(super) fn take_up_pair(&mut self) -> std::io::Result<()> {
        let Some((p0, l0)) = position::read_pair(&self.path) else {
            return Ok(());
        };
        if (self.origin()..=self.end_lsn()).contains(&l0) {
            self.followed = Some((p0, l0));
            return Ok(());
        }
        position::ask_for_a_copy(&self.path)
    }

    /// Where in the followed primary's log this one ends.
    pub(crate) fn followed_pos(&self) -> Option<u64> {
        self.followed.map(|(p0, l0)| p0 + (self.end_lsn() - l0))
    }

    /// [`WalFile::append`] of the bytes the followed primary's log has from
    /// `primary_pos` on.
    pub(crate) fn append_followed(
        &mut self,
        bytes: &[u8],
        primary_pos: u64,
    ) -> std::io::Result<u64> {
        if self.followed_pos() != Some(primary_pos) {
            self.end_followed()?;
            // what is in front of L0 must not be lost behind a durable pair
            self.file.sync_data()?;
            let pair = (primary_pos, self.end_lsn());
            position::write_pair(&self.path, pair)?;
            self.followed = Some(pair);
        }
        self.write(bytes)
    }

    /// The log stops being a copy of the primary's here.
    pub(super) fn end_followed(&mut self) -> std::io::Result<()> {
        match self.followed_pos() {
            Some(pos) => self.end_followed_at(pos),
            None => Ok(()),
        }
    }

    fn end_followed_at(&mut self, pos: u64) -> std::io::Result<()> {
        end_range(&self.path, pos)?;
        self.followed = None;
        Ok(())
    }

    /// The log ends where the followed primary's is at `pos`, whatever the
    /// pair says.
    pub(crate) fn place_followed(&mut self, pos: u64) -> std::io::Result<()> {
        match self.followed_pos() {
            Some(p) if p != pos => self.end_followed_at(pos),
            _ => position::write_applied(&self.path, pos),
        }
    }
}

/// The log at `path` stops being a copy of the primary's, where that one's is
/// at `pos`.
pub(crate) fn end_range(path: &Path, pos: u64) -> std::io::Result<()> {
    position::write_applied(path, pos)?;
    position::remove_pair(path)
}

/// Which part of the log at `path` is the followed primary's: its position
/// `P0`, and the offset in the file it is at.
pub(crate) fn followed_range(path: &Path) -> std::io::Result<Option<(u64, usize)>> {
    let wal = WalFile::open_append(path)?;
    Ok(wal.followed.map(|(p0, l0)| {
        let at = usize::try_from(wal.offset_of(l0)).unwrap_or(usize::MAX);
        (p0, at)
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use position::{read_applied, read_pair, write_pair};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The path of an empty log in a directory of its own.
    pub(crate) fn empty_log(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("spg-wal-file-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("d.wal");
        std::fs::write(&path, b"").unwrap();
        path
    }

    /// The log opened again, as a start does once recovery has cut the zeros.
    fn reopened(w: WalFile) -> WalFile {
        let (path, end) = (w.path.clone(), w.end);
        w.file.set_len(end).unwrap();
        drop(w);
        WalFile::open_append(&path).unwrap()
    }

    fn log(tag: &str) -> WalFile {
        WalFile::open_append(&empty_log(tag)).unwrap()
    }

    #[test]
    fn a_pair_says_where_the_primary_is_over_a_reopen() {
        let mut w = log("round");
        w.append(b"preamble").unwrap();
        w.append_followed(b"", 100).unwrap();
        assert_eq!(read_pair(&w.path), Some((100, 8)));
        let mut w = reopened(w);
        assert_eq!(w.followed_pos(), Some(100), "nothing behind L0");
        w.append_followed(b"abc", 100).unwrap();
        w.append_followed(b"de", 103).unwrap();
        assert_eq!(read_pair(&w.path), Some((100, 8)), "one pair for both");
        assert_eq!(reopened(w).followed_pos(), Some(105));
    }

    #[test]
    fn a_pair_that_cannot_describe_the_log_is_none() {
        let mut w = log("range");
        w.append(b"eight by").unwrap();
        let path = w.path.clone();
        position::write_applied(&path, 100).unwrap();
        write_pair(&path, (100, 9)).unwrap();
        let mut w = reopened(w);
        assert_eq!(w.followed_pos(), None, "L0 behind the end");
        assert_eq!((read_pair(&path), read_applied(&path)), (None, Some(0)));
        w.start_new_file(&path, 50).unwrap();
        write_pair(&path, (100, 49)).unwrap();
        let w = reopened(w);
        assert_eq!(w.followed_pos(), None, "L0 in front of the origin");
        assert_eq!(read_pair(&path), None);
        write_pair(&path, (100, 50)).unwrap();
        let w = reopened(w);
        assert_eq!(w.followed_pos(), Some(100));
        std::fs::write(path.with_file_name("d.wal.follow_base"), [0; 15]).unwrap();
        assert_eq!(reopened(w).followed_pos(), None, "15 bytes");
    }

    /// The log was moved away and its pair was not: a new log as long as the
    /// old one's first part must not take it for its own.
    #[test]
    fn a_pair_left_by_another_log_does_not_come_back() {
        let path = empty_log("left");
        write_pair(&path, (100, 8)).unwrap();
        let mut w = WalFile::open_append(&path).unwrap();
        w.reset_to(b"preamble").unwrap();
        assert_eq!(reopened(w).followed_pos(), None);
    }

    #[test]
    fn an_append_of_its_own_ends_the_pair() {
        let mut w = log("own");
        w.append_followed(b"abc", 100).unwrap();
        w.append(b"its own").unwrap();
        assert_eq!((w.followed_pos(), read_pair(&w.path)), (None, None));
        assert_eq!(read_applied(&w.path), Some(103));
        w.append_followed(b"de", 103).unwrap();
        assert_eq!(reopened(w).followed_pos(), Some(105));
    }

    #[test]
    fn a_new_file_and_a_reset_end_the_pair() {
        let mut w = log("new");
        let path = w.path.clone();
        w.append_followed(b"abc", 100).unwrap();
        w.start_new_file(&path, 3).unwrap();
        assert_eq!((w.followed_pos(), read_pair(&path)), (None, None));
        assert_eq!(read_applied(&path), Some(103));
        w.append_followed(b"de", 103).unwrap();
        w.reset_to(b"preamble").unwrap();
        assert_eq!((w.followed_pos(), read_pair(&path)), (None, None));
        assert_eq!(read_applied(&path), Some(105));
    }

    #[test]
    fn a_cut_moves_the_position_with_the_end() {
        let mut w = log("cut");
        w.append(b"preamble").unwrap();
        w.append_followed(b"abc", 100).unwrap();
        w.cut(9).unwrap();
        assert_eq!(w.followed_pos(), Some(101));
        w.cut(7).unwrap();
        assert_eq!((w.followed_pos(), read_pair(&w.path)), (None, None));
        assert_eq!(read_applied(&w.path), Some(100));
    }

    #[test]
    fn a_position_the_pair_does_not_give_begins_a_new_one() {
        let mut w = log("jump");
        w.append_followed(b"abc", 100).unwrap();
        w.append_followed(b"de", 200).unwrap();
        assert_eq!(read_pair(&w.path), Some((200, 3)));
        assert_eq!(reopened(w).followed_pos(), Some(202));
    }
}
