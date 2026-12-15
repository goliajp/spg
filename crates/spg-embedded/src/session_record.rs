//! The session a statement logged as text was read in.
//!
//! A text a session that is not the fresh one wrote carries that
//! session's image in front of it (`SESSION`; payload as
//! `SessionImage::encode`), framed as the text is and taking no LSN, as
//! the inputs record. A text printed from a syntax tree (a bound
//! statement, a row a cursor named) is written in PostgreSQL's spelling,
//! whatever the session's: when the session reads otherwise, its record
//! is `SESSION_PRINTED`, and the text is read as printed while the
//! session stays the session for everything the statement runs.
//!
//! A committed transaction is one record. When its statements were read
//! in more than one image or spelling, or carry session reads, it is `TX_PARTS`:
//! `[u32 LE n]`, then `n` parts. Each starts with one byte: bit 0 means
//! printed, bit 1 means a length-prefixed record of session reads follows.
//! The image and SQL script follow as length-prefixed fields. An empty
//! image means the fresh session. A part with reads holds one statement.

use spg_engine::{Engine, EngineError, ImageTooLarge, SessionImage};

use crate::split::Lexing;
use crate::{Database, encode_v6_framed};

pub(crate) const SESSION: u8 = 0x06;
pub(crate) const TX_PARTS: u8 = 0x18;
pub(crate) const SESSION_PRINTED: u8 = 0x19;
pub(crate) const SESSION_READS: u8 = 0x1A;
const PRINTED: u8 = 1;
const HAS_READS: u8 = 2;

/// How a logged text is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// As the session itself read it.
    Verbatim,
    /// As the printer writes a syntax tree, in a session that reads otherwise.
    Printed,
}

/// The image of the session the running statement started in, as the
/// log will hold it.
#[derive(Debug)]
pub(crate) struct Logged {
    default: SessionImage,
    at: Option<(u32, u64)>,
    payload: Option<Vec<u8>>,
    printed_differs: bool,
}

impl Logged {
    /// `engine`'s session as it is now is the fresh one.
    pub(crate) fn new(engine: &Engine) -> Self {
        Self {
            default: engine.session_image(),
            at: None,
            payload: None,
            printed_differs: false,
        }
    }

    /// Take the image of the session `engine` acts for, when it changed.
    pub(crate) fn refresh(&mut self, engine: &Engine) -> Result<(), EngineError> {
        let at = (engine.current_session(), engine.session_settings_gen());
        if self.at == Some(at) {
            return Ok(());
        }
        let image = engine.session_image();
        self.payload = if image == self.default {
            None
        } else {
            Some(image.encode(at.0).map_err(too_large)?)
        };
        self.printed_differs =
            image.backslash_escapes || (image.speaks_mysql && !image.mysql_ansi_quotes);
        self.at = Some(at);
        Ok(())
    }

    pub(crate) fn kind(&self, printed: bool) -> Kind {
        if printed && self.printed_differs {
            Kind::Printed
        } else {
            Kind::Verbatim
        }
    }

    pub(crate) fn payload(&self) -> Option<&[u8]> {
        self.payload.as_deref()
    }

    /// The record in front of a `kind` text framed with these fields;
    /// empty in the fresh session.
    pub(crate) fn framed(&self, kind: Kind, prev_lsn: u64, lsn: u64, at: i64) -> Vec<u8> {
        framed(kind, self.payload(), prev_lsn, lsn, at)
    }
}

fn framed(kind: Kind, payload: Option<&[u8]>, prev_lsn: u64, lsn: u64, at: i64) -> Vec<u8> {
    let tag = match kind {
        Kind::Verbatim => SESSION,
        Kind::Printed => SESSION_PRINTED,
    };
    payload
        .map(|p| encode_v6_framed(tag, p, prev_lsn, lsn, at))
        .unwrap_or_default()
}

fn too_large(e: ImageTooLarge) -> EngineError {
    EngineError::Unsupported(format!(
        "a session's settings are too large for the WAL: {e:?}"
    ))
}

/// Statements of one transaction read in one image and written one way.
#[derive(Debug)]
pub(crate) struct TxPart {
    pub(crate) kind: Kind,
    pub(crate) payload: Option<Vec<u8>>,
    pub(crate) reads: Vec<u8>,
    pub(crate) statements: Vec<String>,
}

/// A committed transaction's record at `lsn`: its script, behind its
/// session's record, or its parts.
pub(crate) fn commit_record(parts: &[TxPart], prev_lsn: u64, lsn: u64, at: i64) -> Vec<u8> {
    if let [part] = parts
        && part.reads.is_empty()
    {
        let mut out = framed(part.kind, part.payload.as_deref(), prev_lsn, lsn, at);
        let script = part.script();
        out.extend(encode_v6_framed(
            crate::WAL_V4_TYPE_TX_COMMIT_SQL,
            script.as_bytes(),
            prev_lsn,
            lsn,
            at,
        ));
        return out;
    }
    let mut p = u32::try_from(parts.len())
        .expect("< 4 G parts")
        .to_le_bytes()
        .to_vec();
    let put = |p: &mut Vec<u8>, b: &[u8]| {
        p.extend_from_slice(&u32::try_from(b.len()).expect("< 4 GiB").to_le_bytes());
        p.extend_from_slice(b);
    };
    for part in parts {
        let flags = u8::from(part.kind == Kind::Printed) | (u8::from(!part.reads.is_empty()) << 1);
        p.push(flags);
        if !part.reads.is_empty() {
            put(&mut p, &part.reads);
        }
        put(&mut p, part.payload.as_deref().unwrap_or_default());
        put(&mut p, part.script().as_bytes());
    }
    encode_v6_framed(TX_PARTS, &p, prev_lsn, lsn, at)
}

/// Statements of a logged text read one way.
pub(crate) struct Part<'a> {
    pub(crate) kind: Kind,
    pub(crate) image: Option<SessionImage>,
    pub(crate) sql: &'a str,
    pub(crate) reads: &'a [u8],
}

/// Replay's view of the session records: the one waiting for its text,
/// and the session the statements without one run in.
pub(crate) struct Replaying {
    default: SessionImage,
    held: Option<(Kind, SessionImage)>,
    reads: Vec<u8>,
    seen: u64,
    applied: bool,
}

fn malformed(what: &str, at: usize) -> String {
    format!("WAL {what} at offset {at} is malformed")
}

fn utf8(b: &[u8], at: usize) -> Result<&str, String> {
    std::str::from_utf8(b).map_err(|e| format!("non-UTF-8 SQL at offset {at}: {e}"))
}

impl Replaying {
    /// Replay onto `engine`, whose session as it is now is the fresh one.
    pub(crate) fn new(engine: &Engine) -> Self {
        Self {
            default: engine.session_image(),
            held: None,
            reads: Vec::new(),
            seen: engine.session_settings_gen(),
            applied: false,
        }
    }

    /// Whether `tag` is a session record, which [`Self::hold`] takes.
    pub(crate) fn holds(tag: u8) -> bool {
        matches!(tag, SESSION | SESSION_PRINTED | SESSION_READS)
    }

    pub(crate) fn hold(&mut self, tag: u8, payload: &[u8], at: usize) -> Result<(), String> {
        if tag == SESSION_READS {
            check_reads(payload, at)?;
            self.reads = payload.to_vec();
            return Ok(());
        }
        let (_, image) =
            SessionImage::decode(payload).ok_or_else(|| malformed("session record", at))?;
        let kind = if tag == SESSION_PRINTED {
            Kind::Printed
        } else {
            Kind::Verbatim
        };
        self.held = Some((kind, image));
        Ok(())
    }

    /// The session record waiting for this record goes, used or not.
    pub(crate) fn take(&mut self) -> (Option<(Kind, SessionImage)>, Vec<u8>) {
        (self.held.take(), core::mem::take(&mut self.reads))
    }

    /// The parts of text record `tag`, with `held` the session record in front of it.
    pub(crate) fn parts<'a>(
        tag: u8,
        payload: &'a [u8],
        at: usize,
        held: Option<(Kind, SessionImage)>,
        reads: &'a [u8],
    ) -> Result<Vec<Part<'a>>, String> {
        if tag != TX_PARTS {
            let (kind, image) = held.map_or((Kind::Verbatim, None), |(k, i)| (k, Some(i)));
            let sql = utf8(payload, at)?;
            return Ok(vec![Part {
                kind,
                image,
                sql,
                reads,
            }]);
        }
        let bad = || malformed("transaction parts", at);
        fn field(b: &[u8]) -> Option<(&[u8], &[u8])> {
            let (n, rest) = b.split_first_chunk::<4>()?;
            rest.split_at_checked(u32::from_le_bytes(*n) as usize)
        }
        let (n, mut rest) = payload.split_first_chunk::<4>().ok_or_else(bad)?;
        let mut parts = Vec::new();
        for _ in 0..u32::from_le_bytes(*n) {
            let (&flags, after) = rest.split_first().ok_or_else(bad)?;
            if flags & !(PRINTED | HAS_READS) != 0 {
                return Err(bad());
            }
            let (reads, after) = if flags & HAS_READS == 0 {
                (&[][..], after)
            } else {
                let (reads, after) = field(after).ok_or_else(bad)?;
                check_reads(reads, at)?;
                (reads, after)
            };
            let (image, after) = field(after).ok_or_else(bad)?;
            let (sql, after) = field(after).ok_or_else(bad)?;
            rest = after;
            let kind = if flags & PRINTED == 0 {
                Kind::Verbatim
            } else {
                Kind::Printed
            };
            let image = match image {
                [] => None,
                b => Some(SessionImage::decode(b).ok_or_else(bad)?.1),
            };
            parts.push(Part {
                kind,
                image,
                sql: utf8(sql, at)?,
                reads,
            });
        }
        if !rest.is_empty() {
            return Err(bad());
        }
        Ok(parts)
    }

    /// Make `part`'s session current; how its text splits into statements.
    pub(crate) fn enter(&mut self, engine: &mut Engine, part: &Part<'_>) -> Lexing {
        let Some(image) = &part.image else {
            return Lexing::LEGACY;
        };
        engine.restore_session_image(image);
        self.applied = true;
        match part.kind {
            Kind::Printed => Lexing::PRINTED,
            Kind::Verbatim => Lexing::verbatim(image),
        }
    }

    /// A part ran: what follows it starts from the fresh session again,
    /// unless an older release wrote it, which ran everything on one session.
    pub(crate) fn leave(&mut self, engine: &mut Engine, older: bool) {
        let applied = core::mem::take(&mut self.applied);
        if !older && (applied || engine.session_settings_gen() != self.seen) {
            self.restore(engine);
        }
    }

    /// A chunk names this release: what an older one left of the session goes.
    pub(crate) fn this_release(&mut self, engine: &mut Engine) {
        if engine.session_settings_gen() != self.seen {
            self.restore(engine);
        }
    }

    fn restore(&mut self, engine: &mut Engine) {
        engine.restore_session_image(&self.default);
        self.seen = engine.session_settings_gen();
    }
}

fn check_reads(payload: &[u8], at: usize) -> Result<(), String> {
    spg_storage::keyed_redo::decode_named_values(payload)
        .map(|_| ())
        .map_err(|_| malformed("session reads", at))
}

impl Database {
    /// Note the session the statement starting now runs in, for the log.
    pub(crate) fn note_session(&mut self) -> Result<(), EngineError> {
        if self.persistence.is_some() {
            self.session_log.refresh(&self.engine)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_record_types_are_distinct() {
        let mut tags = [
            crate::WAL_V3_TYPE_AUTO_COMMIT_SQL,
            crate::WAL_V3_TYPE_DURABILITY_CHECKPOINT,
            crate::WAL_V4_TYPE_AUTO_COMMIT_SQL,
            crate::WAL_V4_TYPE_CHECKPOINT_MARKER,
            crate::WAL_V4_TYPE_TX_COMMIT_SQL,
            crate::WAL_V5_TYPE_ROW_REDO,
            crate::replay_statement::VERSION,
            crate::replay_statement::INPUTS,
            crate::kept_commits::RECORD,
            crate::row_changes::RECORD,
            SESSION,
            SESSION_PRINTED,
            TX_PARTS,
            SESSION_READS,
        ];
        tags.sort_unstable();
        assert!(
            tags.windows(2).all(|pair| pair[0] != pair[1]),
            "{tags:02x?}"
        );
    }
}
