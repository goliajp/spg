//! A connection whose answers are told in one line each, as the scene files
//! write them: the rows `(a,b)`, an error with its SQLSTATE, the command tag.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use spg_wire::{Frame, Op, WireValue};

use crate::common;
use crate::e2e_error_position_900::{field, send_msg};
use crate::e2e_mysqlwire_query as my;
use crate::e2e_table_locks_920::connect;

/// How long an answer that is due may take.
const DUE: Duration = Duration::from_secs(10);

pub(super) enum Session {
    Postgres(Wire),
    Mysql(TcpStream),
    Native(TcpStream),
}

/// A PostgreSQL connection and what of its answers has arrived.
pub(super) struct Wire {
    s: TcpStream,
    buf: Vec<u8>,
    lost: bool,
}

impl Session {
    pub(super) fn postgres(addr: &str) -> Self {
        Self::Postgres(Wire {
            s: connect(addr),
            buf: Vec::new(),
            lost: false,
        })
    }

    pub(super) fn mysql(addr: &str) -> Self {
        Self::Mysql(my::auth_open_mode(addr))
    }

    pub(super) fn native(addr: &str) -> Self {
        let s = common::connect_to(addr);
        s.set_read_timeout(Some(DUE)).unwrap();
        Self::Native(s)
    }

    /// Send `sql` and leave its answer for later.
    pub(super) fn send(&mut self, sql: &str, extended: bool) {
        match self {
            Self::Mysql(s) => my::send_query(s, sql),
            Self::Native(s) => {
                let mut frame = Vec::new();
                spg_wire::encode(&spg_wire::build_query(sql), &mut frame).unwrap();
                s.write_all(&frame).unwrap();
            }
            Self::Postgres(w) if extended => {
                let mut parse = vec![0];
                parse.extend_from_slice(sql.as_bytes());
                parse.extend_from_slice(&[0; 3]);
                send_msg(&mut w.s, b'P', &parse);
                send_msg(&mut w.s, b'B', &[0; 8]);
                send_msg(&mut w.s, b'D', b"P\0");
                send_msg(&mut w.s, b'E', &[0; 5]);
                send_msg(&mut w.s, b'S', &[]);
            }
            Self::Postgres(w) => {
                send_msg(&mut w.s, b'Q', &[sql.as_bytes(), &[0]].concat());
            }
        }
    }

    /// `COPY … FROM STDIN` of one line.
    pub(super) fn copy(&mut self, sql: &str, line: &str) -> String {
        self.send(sql, false);
        let Self::Postgres(w) = self else {
            panic!("COPY on another protocol")
        };
        send_msg(&mut w.s, b'd', format!("{line}\n").as_bytes());
        send_msg(&mut w.s, b'c', &[]);
        self.answer(DUE).expect("the answer to COPY")
    }

    /// The whole answer, or `None` when it has not arrived `within` that time.
    pub(super) fn answer(&mut self, within: Duration) -> Option<String> {
        match self {
            Self::Mysql(s) => Some(mysql_answer(s)),
            Self::Native(s) => Some(native_answer(s)),
            Self::Postgres(w) => w.arrived(within).then(|| w.answer()),
        }
    }

    pub(super) fn ask(&mut self, sql: &str, extended: bool) -> Option<String> {
        self.send(sql, extended);
        self.answer(DUE)
    }

    /// The rows `sql` reads: `(1,1) (2,2)`, or `none`.
    pub(super) fn rows(&mut self, sql: &str) -> String {
        let said = self.ask(sql, false).unwrap_or_else(|| "WAITS".into());
        match said.rsplit_once("SELECT ") {
            Some(("", _)) => "none".into(),
            Some((rows, _)) => rows.trim_end().into(),
            None => said,
        }
    }
}

impl Wire {
    /// The type and body of the message at `at`, and where the next begins.
    fn message(&self, at: usize) -> Option<(u8, &[u8], usize)> {
        let head = self.buf.get(at..at + 5)?;
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let end = at + 1 + len;
        Some((head[0], self.buf.get(at + 5..end)?, end))
    }

    fn complete(&self) -> bool {
        let mut at = 0;
        while let Some((ty, _, next)) = self.message(at) {
            if ty == b'Z' {
                return true;
            }
            at = next;
        }
        false
    }

    fn arrived(&mut self, within: Duration) -> bool {
        let until = Instant::now() + within;
        let mut chunk = [0; 8192];
        while !self.lost && !self.complete() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            self.s.set_read_timeout(Some(left)).unwrap();
            match self.s.read(&mut chunk) {
                Ok(0) => self.lost = true,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => self.lost = true,
            }
        }
        true
    }

    fn answer(&mut self) -> String {
        let (mut at, mut said) = (0, Vec::new());
        while let Some((ty, body, next)) = self.message(at) {
            at = next;
            match ty {
                b'D' => said.push(cells(body)),
                b'E' | b'N' => {
                    let part = |code| field(body, code).unwrap_or_default();
                    said.push(format!("{} {} {}", part(b'S'), part(b'C'), part(b'M')));
                }
                b'C' => {
                    said.push(String::from_utf8_lossy(&body[..body.len() - 1]).into_owned());
                }
                b'Z' => break,
                _ => {}
            }
        }
        self.buf.drain(..at);
        if self.lost {
            said.push("CONNECTION LOST".into());
        }
        said.join(" ")
    }
}

/// A `DataRow` as `(a,b)`.
fn cells(body: &[u8]) -> String {
    let (mut at, mut out) = (2, Vec::new());
    while at < body.len() {
        let len = i32::from_be_bytes(body[at..at + 4].try_into().unwrap());
        at += 4;
        let Ok(len) = usize::try_from(len) else {
            out.push("NULL".into());
            continue;
        };
        out.push(String::from_utf8_lossy(&body[at..at + len]).into_owned());
        at += len;
    }
    format!("({})", out.join(","))
}

/// `OK <rows changed>`, the rows read, or the error.
fn mysql_answer(s: &mut TcpStream) -> String {
    let (_, head) = my::read_packet(s);
    match head[0] {
        0xff => {
            let code = u16::from_le_bytes([head[1], head[2]]);
            return format!("ERROR {code} {}", String::from_utf8_lossy(&head[3..]));
        }
        0x00 => return format!("OK {}", my::read_lenenc(&head, 1).0),
        _ => {}
    }
    let columns = usize::from(head[0]);
    // the column definitions and the packet that ends them
    for _ in 0..=columns {
        my::read_packet(s);
    }
    let mut rows = Vec::new();
    loop {
        let (_, p) = my::read_packet(s);
        if p[0] == 0xfe && p.len() < 9 {
            return rows.join(" ");
        }
        let (mut at, mut out) = (0, Vec::new());
        for _ in 0..columns {
            let (len, head) = my::read_lenenc(&p, at);
            let from = at + head;
            at = from + usize::try_from(len).unwrap();
            out.push(String::from_utf8_lossy(&p[from..at]).into_owned());
        }
        rows.push(format!("({})", out.join(",")));
    }
}

/// `OK <rows changed>`, the rows read, or `ERROR`: the native protocol has no
/// SQLSTATE.
fn native_answer(s: &mut TcpStream) -> String {
    let mut rows = Vec::new();
    loop {
        let mut head = [0; spg_wire::FRAME_HEADER_LEN];
        s.read_exact(&mut head).unwrap();
        let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let mut payload = vec![0; len];
        s.read_exact(&mut payload).unwrap();
        let op = Op::from_byte(head[4]).unwrap();
        let frame = Frame { op, payload };
        match frame.op {
            Op::DataRow => rows.push(spg_wire::parse_data_row(&frame).unwrap()),
            Op::DataRowBatch => rows.extend(spg_wire::parse_data_row_batch(&frame).unwrap()),
            Op::ErrorResponse => return "ERROR".into(),
            Op::CommandComplete if rows.is_empty() => {
                let changed = spg_wire::parse_command_complete(&frame).unwrap();
                return format!("OK {changed}");
            }
            Op::CommandComplete => break,
            _ => {}
        }
    }
    let told: Vec<String> = rows.iter().map(|row| native_cells(row)).collect();
    told.join(" ")
}

fn native_cells(row: &[WireValue]) -> String {
    let cells: Vec<String> = (row.iter())
        .map(|value| match value {
            WireValue::Int(n) => n.to_string(),
            WireValue::BigInt(n) => n.to_string(),
            WireValue::Text(text) => text.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    format!("({})", cells.join(","))
}
