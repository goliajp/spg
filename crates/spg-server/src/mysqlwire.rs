// MySQL wire protocol is a hand-rolled binary protocol. Casts
// between integer widths (u24 lengths, u16 cap-flag halves) and
// verbose match arms are inherent to the format. Allowlist
// scoped to this file, mirroring pgwire.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unreadable_literal
)]

//! v7.17.0 Phase 3.P0-70 — MySQL wire-protocol compatibility shim
//! (foundation: HandshakeV10 + HandshakeResponse41 packet framing).
//!
//! Opt-in: set `SPG_MYSQLWIRE_ADDR=127.0.0.1:3307` (or any
//! host:port) and the server starts a third TCP listener (after
//! native + pgwire) that talks the MySQL `Protocol::HandshakeV10`
//! handshake. Goal of the full Segment G is "mysql CLI / DBeaver
//! / MySQL Workbench / sqlx-mysql can connect against the same
//! Engine instance".
//!
//! P0-70 lands the framing + handshake exchange ONLY. The
//! follow-on P0s wire auth verification (P0-71/P0-72), command
//! handling (P0-73/P0-74/P0-75), binary result encoding (P0-76),
//! and SSL upgrade (P0-77).
//!
//! Packet framing is fixed (every MySQL packet on the wire):
//!   bytes 0..3 — payload length, little-endian u24
//!   byte  3    — sequence id (starts at 0 from the server's
//!                first greeting, then client and server
//!                alternate seqno increments per RTT step)
//!   bytes 4..  — payload bytes
//!
//! Reference: <https://dev.mysql.com/doc/dev/mysql-server/latest/page_protocol_basic_packets.html>

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

use spg_engine::QueryResult;
use spg_storage::{ColumnSchema, DataType, Value};

use crate::ServerState;
use crate::StatementScope;

/// v7.17.0 Phase 3.P0-77 — trait object surface that bridges
/// plain TCP and the rustls-wrapped TLS stream. Every command-
/// loop helper takes `&mut dyn ConnIo` so we don't have to
/// monomorphise the entire surface twice. Blanket impl below
/// covers both `std::net::TcpStream` and
/// `rustls::Stream<'_, ServerConnection, TcpStream>`.
pub(crate) trait ReadWrite: Read + Write {}
impl<T: Read + Write + ?Sized> ReadWrite for T {}

// ---- capability flags ---------------------------------------

/// CLIENT_LONG_PASSWORD — historical (use ≥ 4.1 password).
pub(crate) const CLIENT_LONG_PASSWORD: u32 = 0x0000_0001;
/// CLIENT_FOUND_ROWS — affected-rows reports matched rather than
/// changed.
pub(crate) const CLIENT_FOUND_ROWS: u32 = 0x0000_0002;
/// CLIENT_LONG_FLAG — full column flag mask.
pub(crate) const CLIENT_LONG_FLAG: u32 = 0x0000_0004;
/// CLIENT_CONNECT_WITH_DB — schema name follows in
/// HandshakeResponse.
pub(crate) const CLIENT_CONNECT_WITH_DB: u32 = 0x0000_0008;
/// CLIENT_PROTOCOL_41 — modern protocol shape (we always
/// advertise this).
pub(crate) const CLIENT_PROTOCOL_41: u32 = 0x0000_0200;
/// CLIENT_TRANSACTIONS — server reports transaction status flags.
pub(crate) const CLIENT_TRANSACTIONS: u32 = 0x0000_2000;
/// CLIENT_SECURE_CONNECTION — uses the 4.1+ auth response shape.
pub(crate) const CLIENT_SECURE_CONNECTION: u32 = 0x0000_8000;
/// CLIENT_PLUGIN_AUTH — server names an auth plugin in
/// HandshakeV10 and may issue AuthSwitchRequest mid-handshake.
pub(crate) const CLIENT_PLUGIN_AUTH: u32 = 0x0008_0000;
/// CLIENT_CONNECT_ATTRS — k=v attrs follow auth response.
pub(crate) const CLIENT_CONNECT_ATTRS: u32 = 0x0010_0000;
/// CLIENT_PLUGIN_AUTH_LENENC_CLIENT_DATA — auth response length
/// is length-encoded, not 1-byte.
pub(crate) const CLIENT_PLUGIN_AUTH_LENENC_CLIENT_DATA: u32 = 0x0020_0000;
/// CLIENT_DEPRECATE_EOF — replace EOF packets with OK packets.
pub(crate) const CLIENT_DEPRECATE_EOF: u32 = 0x0100_0000;
/// v7.17.0 Phase 3.P0-77 — CLIENT_SSL. Advertised in the
/// greeting so any MySQL client that supports the
/// `Protocol::SSLRequest` mid-handshake upgrade can opt in.
pub(crate) const CLIENT_SSL: u32 = 0x0000_0800;

/// Server-advertised capability mask for P0-70. Each follow-on
/// P0 ORs additional bits in as it implements the feature
/// (SSL, multi-result, etc.).
pub(crate) const SERVER_CAPABILITIES: u32 = CLIENT_LONG_PASSWORD
    | CLIENT_FOUND_ROWS
    | CLIENT_LONG_FLAG
    | CLIENT_CONNECT_WITH_DB
    | CLIENT_PROTOCOL_41
    | CLIENT_TRANSACTIONS
    | CLIENT_SECURE_CONNECTION
    | CLIENT_PLUGIN_AUTH
    | CLIENT_DEPRECATE_EOF
    | CLIENT_SSL;

/// v7.39 (round 504) — the capabilities the client ACTUALLY took.
///
/// `SERVER_CAPABILITIES` is what we offer; the client answers with the
/// subset it accepts, and the encoders below must follow the answer. They
/// used to follow the offer, which is only ever right when every client
/// accepts everything — and MariaDB's client library does not implement
/// CLIENT_DEPRECATE_EOF at all. So SPG framed every result set in the
/// modern form, and a real `mariadb` CLI could not read one: `SELECT 1`
/// came back as `ERROR 2000 (HY000) Unknown or undefined error code`,
/// with nothing wrong on the server side to log.
///
/// The handshake response was already parsed into `client_capabilities`
/// and then dropped on the floor. This carries it.
#[derive(Clone, Copy)]
pub(crate) struct ClientCaps(u32);

impl ClientCaps {
    pub(crate) const fn new(bits: u32) -> Self {
        Self(bits)
    }

    /// Result sets carry no intermediate EOF and end with an OK packet;
    /// otherwise both markers are EOF packets.
    pub(crate) const fn deprecate_eof(self) -> bool {
        self.0 & CLIENT_DEPRECATE_EOF != 0
    }
}

/// utf8mb4 collation id — what MySQL 8.0+ servers advertise by
/// default.
const CHARSET_UTF8MB4: u8 = 0xff;

/// SERVER_STATUS_AUTOCOMMIT (we always run autocommit until
/// BEGIN is wired in a later P0).
const SERVER_STATUS_AUTOCOMMIT: u16 = 0x0002;
/// v7.39 (round 316, V37) — set from `BEGIN` until the COMMIT or
/// ROLLBACK that closes the block. Measured against MariaDB 11: the bit
/// rides on the BEGIN's own OK packet, on every OK inside the block, on
/// a result set's terminating packet, and on COM_PING — every packet
/// that carries status flags reports the CURRENT state. Clients that
/// probe "is this pooled connection clean?" read exactly this.
const SERVER_STATUS_IN_TRANS: u16 = 0x0001;

/// The status flags to report right now. Both bits are live: the
/// transaction bit is read from THIS connection's slot (never the
/// engine-global view), and `AUTOCOMMIT` follows the session's own
/// setting — v7.39 (round 331, V50) — where it used to be a constant.
/// Measured on MariaDB 11: `SET autocommit=0` clears it.
/// v7.39 (round 331, V50) — with autocommit off MySQL runs inside an
/// implicit transaction: the first statement after a COMMIT / ROLLBACK
/// opens one, and nothing is durable until the client says so. Measured
/// on MariaDB 11: the session sees its own write, ROLLBACK discards it,
/// and a disconnect without COMMIT loses it.
///
/// 9.2.0 — the log sees this BEGIN like any other: held until the
/// transaction writes, then written in front of it. Unmarked, the
/// transaction's COMMIT was logged as outside any transaction, and
/// recovery rolled back what it had committed.
fn open_implicit_transaction(
    engine: &mut spg_engine::Engine,
    conn_tx_id: spg_engine::TxId,
    autocommit: bool,
    sql: &str,
    conn_state: &crate::ConnState,
) {
    if !autocommit
        && !is_tx_control(sql)
        && !engine.is_tx_open(conn_tx_id)
        && engine.execute_in("BEGIN", conn_tx_id).is_ok()
    {
        conn_state
            .tx_unlogged
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// 9.2.0 — when a statement waiting for a row lock gives up: the session's
/// `innodb_lock_wait_timeout` from now (MySQL 9.7.2: 50 s by default,
/// then 1205). The MySQL wire waited forever.
fn mysql_lock_deadline(state: &Arc<ServerState>) -> std::time::Instant {
    let secs = crate::handles::local(state).map_or(50, |e| e.mysql_lock_wait_timeout_secs());
    std::time::Instant::now() + std::time::Duration::from_secs(secs)
}

/// 9.2.0 — MySQL rolls the whole transaction back when a statement in it
/// loses a deadlock (InnoDB); the engine leaves that to the host because a
/// ROLLBACK writes the committed catalog, which the statement's read
/// section could not. Only the ROLLBACK's failure to log is reported: were
/// its record lost, recovery rolls the unclosed transaction back anyway.
fn roll_back_after_deadlock(
    state: &Arc<ServerState>,
    session_id: u32,
    conn_tx_id: spg_engine::TxId,
    conn_state: &crate::ConnState,
    outcome: &Result<QueryResult, spg_engine::EngineError>,
) -> std::io::Result<crate::pgwire::Logged> {
    if !matches!(outcome, Err(spg_engine::EngineError::LockDeadlock)) {
        return Ok(crate::pgwire::Logged::default());
    }
    let Ok(mut engine) = crate::handles::write(state) else {
        return Ok(crate::pgwire::Logged::default());
    };
    if !engine.is_tx_open(conn_tx_id) {
        return Ok(crate::pgwire::Logged::default());
    }
    engine.set_current_session(session_id);
    let r = engine.execute_in("ROLLBACK", conn_tx_id);
    crate::pgwire::log_wire_statement(state, &mut engine, "ROLLBACK", &r, conn_state)
}

fn tx_status(state: &Arc<ServerState>, conn_tx_id: spg_engine::TxId, autocommit: bool) -> u16 {
    // 9.2.0 — the connection's own transaction: no section.
    let in_tx = crate::handles::local(state).is_ok_and(|e| e.is_tx_open(conn_tx_id));
    let mut flags = 0;
    if autocommit {
        flags |= SERVER_STATUS_AUTOCOMMIT;
    }
    if in_tx {
        flags |= SERVER_STATUS_IN_TRANS;
    }
    flags
}

/// Auth plugin name advertised in the initial HandshakeV10. We
/// pick `mysql_native_password` since it's the simplest and
/// every client speaks it. v7.17.0 Phase 3.P0-72 also accepts
/// `caching_sha2_password` in the client's HandshakeResponse —
/// see `verify_native_password` / `verify_caching_sha2`.
pub(crate) const AUTH_PLUGIN_NATIVE: &str = "mysql_native_password";
/// v7.17.0 Phase 3.P0-72 — MySQL 8.0+ default plugin name.
pub(crate) const AUTH_PLUGIN_CACHING_SHA2: &str = "caching_sha2_password";

// ---- listener bootstrap -------------------------------------

/// Spawn the MySQL-wire listener thread. Returns once the
/// listener is bound (so the parent can log "listening on …").
/// Each accepted connection runs its own thread that owns the
/// `Conn` state — same shape as `pgwire::spawn_listener`.
///
/// # Errors
/// Surfaces bind / address errors from `TcpListener::bind`.
pub fn spawn_listener(
    addr: &str,
    state: Arc<ServerState>,
) -> std::io::Result<std::net::SocketAddr> {
    let listener = TcpListener::bind(addr)?;
    let local = listener.local_addr()?;
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                continue;
            };
            let state = Arc::clone(&state);
            thread::spawn(move || {
                if let Err(e) = handle_conn(stream, &state) {
                    eprintln!("spg-server: mysql-wire conn error: {e}");
                }
            });
        }
    });
    Ok(local)
}

fn handle_conn(mut stream: TcpStream, state: &Arc<ServerState>) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    // v7.39 (round 318, V51) — shutdown handle for KILL CONNECTION.
    // Cloned before the TLS wrapper borrows the stream.
    let sock = stream.try_clone().ok();

    // ---- HandshakeV10 (server → client) ----------------------
    //
    // v7.39 (round 317, V36) — a genuinely unique connection id from
    // the process-wide allocator, shared with pgwire. It used to be the
    // socket's LOCAL port, i.e. the listener's port, identical for every
    // accepted connection: the greeting, `CONNECTION_ID()` and
    // `SHOW PROCESSLIST` all named the same id no matter which client
    // asked, so nothing could address one specific connection. It is now
    // one id used everywhere — greeting, engine session key, activity
    // registry, and the `pg_backend_pid()` thread slot.
    let conn_id = crate::alloc_conn_id();
    // 20-byte auth-plugin-data scramble, derived from the connection id.
    // Now that the id really varies per connection so does the scramble
    // (before this every client was handed identical challenge bytes).
    let scramble = generate_scramble(conn_id);

    let mut greeting = HandshakeV10Greeting {
        protocol_version: 10,
        server_version: server_version_string(),
        connection_id: conn_id,
        scramble: scramble.clone(),
        capability_flags: SERVER_CAPABILITIES,
        character_set: CHARSET_UTF8MB4,
        status_flags: SERVER_STATUS_AUTOCOMMIT,
        auth_plugin_name: AUTH_PLUGIN_NATIVE.to_string(),
    };
    // seqno starts at 0 for the server's first greeting.
    write_packet(&mut stream, 0, &encode_handshake_v10(&greeting))?;

    // ---- SSLRequest / HandshakeResponse41 (client → server) ----
    //
    // v7.17.0 Phase 3.P0-77 — the first client packet can be
    // either a 32-byte `Protocol::SSLRequest` (cap flags + max
    // packet + charset + 23-byte filler, NO username) that
    // triggers a mid-handshake TLS upgrade, or a full
    // HandshakeResponse41. Detect by length + CLIENT_SSL bit.
    let (seqno_in, payload) = read_packet(&mut stream)?;
    if seqno_in != 1 {
        return write_packet(
            &mut stream,
            seqno_in.wrapping_add(1),
            &encode_err_packet(
                1043,
                "08S01",
                &format!("bad handshake: expected client seqno 1, got {seqno_in}"),
            ),
        );
    }
    if looks_like_ssl_request(&payload) {
        // ---- TLS upgrade ----
        let mut tls_conn = match build_server_connection() {
            Ok(c) => c,
            Err(e) => {
                return write_packet(
                    &mut stream,
                    seqno_in.wrapping_add(1),
                    &encode_err_packet(
                        2026,
                        "08000",
                        &format!("SSL: server config init failed: {e}"),
                    ),
                );
            }
        };
        // rustls::Stream owns the bridge between the connection
        // state and the TCP socket. complete_io drives both
        // halves of the handshake bytes through the socket. Then
        // we read the post-handshake HandshakeResponse41 packet
        // off the encrypted stream.
        let mut tls_stream = rustls::Stream::new(&mut tls_conn, &mut stream);
        let (seqno_in, payload) = read_packet(&mut tls_stream)?;
        let parsed = match parse_handshake_response_41(&payload) {
            Ok(r) => r,
            Err(msg) => {
                return write_packet(
                    &mut tls_stream,
                    seqno_in.wrapping_add(1),
                    &encode_err_packet(1043, "08S01", &msg),
                );
            }
        };
        let scramble = std::mem::take(&mut greeting.scramble);
        return complete_auth_and_command(
            &mut tls_stream,
            state,
            &parsed,
            &scramble,
            seqno_in,
            conn_id,
            sock,
        );
    }
    let parsed = match parse_handshake_response_41(&payload) {
        Ok(r) => r,
        Err(msg) => {
            return write_packet(
                &mut stream,
                seqno_in.wrapping_add(1),
                &encode_err_packet(1043, "08S01", &msg),
            );
        }
    };

    // v7.17.0 Phase 3.P0-71 / P0-72 — verify the auth response.
    // Open mode (engine has no users) accepts any client and
    // sends OK; users-present mode dispatches on the plugin
    // name the client claimed:
    //   * `mysql_native_password` → SHA1(SHA1(pw)) proof
    //   * `caching_sha2_password` → SHA256(SHA256(pw)) fast path,
    //     followed by an Auth More Data (0x01 + 0x03 fast auth
    //     success) packet then OK. RSA full-auth is a v7.18
    //     carve-out — fast-path failures surface as Access
    //     Denied here.
    let scramble = std::mem::take(&mut greeting.scramble);
    complete_auth_and_command(
        &mut stream,
        state,
        &parsed,
        &scramble,
        seqno_in,
        conn_id,
        sock,
    )
}

/// v7.17.0 Phase 3.P0-77 — auth verification + command loop
/// generic over the underlying stream. Plain-TCP and TLS paths
/// converge here so the auth code only exists once.
fn complete_auth_and_command(
    stream: &mut dyn ReadWrite,
    state: &Arc<ServerState>,
    parsed: &HandshakeResponse41,
    scramble: &[u8],
    seqno_in: u8,
    conn_id: u32,
    sock: Option<TcpStream>,
) -> std::io::Result<()> {
    let auth_outcome = verify_handshake_response(state, parsed, scramble);
    let reply_seqno = seqno_in.wrapping_add(1);
    match auth_outcome {
        AuthOutcome::Ok => {
            // No statement has run yet, so no transaction can be open.
            write_packet(
                stream,
                reply_seqno,
                &encode_ok_packet(SERVER_STATUS_AUTOCOMMIT),
            )?;
        }
        AuthOutcome::CachingSha2FastAuthOk => {
            write_packet(stream, reply_seqno, &[0x01, 0x03])?;
            write_packet(
                stream,
                reply_seqno.wrapping_add(1),
                &encode_ok_packet(SERVER_STATUS_AUTOCOMMIT),
            )?;
        }
        AuthOutcome::AccessDenied(msg) => {
            return write_packet(stream, reply_seqno, &encode_err_packet(1045, "28000", &msg));
        }
        AuthOutcome::PluginMismatch(plugin) => {
            return write_packet(
                stream,
                reply_seqno,
                &encode_err_packet(
                    1251,
                    "08004",
                    &format!(
                        "auth plugin {plugin:?} not yet supported — Segment G covers mysql_native_password and caching_sha2_password (fast path)",
                    ),
                ),
            );
        }
    }
    command_loop(
        stream,
        state,
        conn_id,
        &parsed.username,
        parsed.database.clone().unwrap_or_default(),
        sock,
        ClientCaps::new(parsed.client_capabilities),
    )
}

/// v7.17.0 Phase 3.P0-77 — detect the `Protocol::SSLRequest`
/// packet shape: exactly 32 bytes (cap flags 4 + max packet 4 +
/// charset 1 + 23-byte reserved filler) AND the CLIENT_SSL bit
/// is set in the cap flags. HandshakeResponse41 always has more
/// than 32 bytes (at least a username + auth bytes), so the
/// disambiguation is unambiguous.
fn looks_like_ssl_request(payload: &[u8]) -> bool {
    if payload.len() != 32 {
        return false;
    }
    let caps = u32::from_le_bytes(payload[..4].try_into().unwrap_or([0; 4]));
    caps & CLIENT_SSL != 0
}

/// v7.17.0 Phase 3.P0-77 — build a rustls server connection
/// against the process-global self-signed cert. The cert is
/// minted lazily on first connection so the listener startup
/// cost stays zero when nothing's connected yet. Operator
/// deployments that need a real cert hook `SPG_MYSQLWIRE_TLS_*`
/// env vars in a follow-on commit.
pub(crate) fn build_server_connection() -> Result<rustls::ServerConnection, String> {
    let cfg = tls_server_config()?;
    rustls::ServerConnection::new(cfg).map_err(|e| format!("rustls accept: {e}"))
}

/// The process-global TLS config, paired with the SCRAM-SHA-256-PLUS
/// channel-binding data derived from the leaf cert (None when it can't be
/// computed — see `channel_binding_hash`).
type TlsState = (Arc<rustls::ServerConfig>, Option<[u8; 32]>);

fn tls_state() -> Result<TlsState, String> {
    static STATE: std::sync::OnceLock<Result<TlsState, String>> = std::sync::OnceLock::new();
    STATE
        .get_or_init(|| {
            // Install the ring crypto provider if no provider has
            // been registered yet. rustls 0.23 demands an explicit
            // pick; ring is what we depend on.
            let _ = rustls::crypto::ring::default_provider().install_default();

            // v7.39 (TLS Phase 2) — an operator can supply a real cert chain +
            // private key (PEM) via SPG_TLS_CERT / SPG_TLS_KEY; production
            // clients reject the self-signed default. Both must be set to opt
            // in; otherwise fall back to the lazily-minted self-signed
            // `localhost` cert.
            let cert_env = std::env::var("SPG_TLS_CERT").ok().filter(|s| !s.is_empty());
            let key_env = std::env::var("SPG_TLS_KEY").ok().filter(|s| !s.is_empty());
            let (cert_chain, key_der) = match (cert_env, key_env) {
                (Some(cert_path), Some(key_path)) => load_operator_pem(&cert_path, &key_path)?,
                (Some(_), None) | (None, Some(_)) => {
                    return Err(
                        "TLS: SPG_TLS_CERT and SPG_TLS_KEY must both be set (or neither)".into(),
                    );
                }
                (None, None) => self_signed_cert()?,
            };
            // v7.39 (TLS/SCRAM Phase 3) — the `tls-server-end-point` channel
            // binding (RFC 5929) for SCRAM-SHA-256-PLUS: the hash of the leaf
            // cert DER, computed with the cert's own signature hash. We can
            // only produce it when that hash is SHA-256 (spg-crypto has no
            // SHA-384/512); otherwise channel binding is not offered.
            let cb_hash = cert_chain
                .first()
                .and_then(|c| channel_binding_hash(c.as_ref()));
            let cfg = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(cert_chain, key_der)
                .map_err(|e| format!("rustls cert: {e}"))?;
            Ok((Arc::new(cfg), cb_hash))
        })
        .clone()
}

fn tls_server_config() -> Result<Arc<rustls::ServerConfig>, String> {
    tls_state().map(|(cfg, _)| cfg)
}

/// v7.39 (TLS/SCRAM Phase 3) — the `tls-server-end-point` channel-binding data
/// SCRAM-SHA-256-PLUS binds to, or None when TLS isn't configured or the leaf
/// cert's signature hash isn't SHA-256.
pub(crate) fn tls_channel_binding_hash() -> Option<[u8; 32]> {
    tls_state().ok().and_then(|(_, h)| h)
}

/// RFC 5929 §4.1 `tls-server-end-point`: the hash of the DER-encoded server
/// certificate, using the hash from the cert's own `signatureAlgorithm`
/// (MD5/SHA-1 upgraded to SHA-256). We return `Some(SHA-256(der))` only when
/// the signature hash is SHA-256 — the one hash spg-crypto implements — so the
/// value we bind matches exactly what an RFC-5929 client computes; any other
/// signature algorithm yields None (channel binding simply isn't advertised).
fn channel_binding_hash(der: &[u8]) -> Option<[u8; 32]> {
    // Certificate ::= SEQUENCE { tbsCertificate SEQUENCE, signatureAlgorithm
    // SEQUENCE { algorithm OID, ... }, signatureValue BIT STRING }.
    let (outer_tag, outer_start, _outer_len) = der_read_tlv(der, 0)?;
    if outer_tag != 0x30 {
        return None;
    }
    // First element of the outer SEQUENCE is tbsCertificate; skip past it.
    let (tbs_tag, tbs_start, tbs_len) = der_read_tlv(der, outer_start)?;
    if tbs_tag != 0x30 {
        return None;
    }
    let sigalg_pos = tbs_start + tbs_len;
    let (sa_tag, sa_start, _sa_len) = der_read_tlv(der, sigalg_pos)?;
    if sa_tag != 0x30 {
        return None;
    }
    // First element of signatureAlgorithm is the algorithm OID.
    let (oid_tag, oid_start, oid_len) = der_read_tlv(der, sa_start)?;
    if oid_tag != 0x06 {
        return None;
    }
    let oid = &der[oid_start..oid_start + oid_len];
    // sha256WithRSAEncryption 1.2.840.113549.1.1.11 and ecdsa-with-SHA256
    // 1.2.840.10045.4.3.2 — the two common SHA-256 signature OIDs (the latter
    // is rcgen's default for the self-signed cert).
    const SHA256_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
    const ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
    if oid == SHA256_RSA || oid == ECDSA_SHA256 {
        Some(spg_crypto::sha256::hash(der))
    } else {
        None
    }
}

/// Minimal DER TLV reader: at `pos`, returns `(tag, content_start, content_len)`
/// handling short- and long-form lengths. None if the frame runs past `buf`.
fn der_read_tlv(buf: &[u8], pos: usize) -> Option<(u8, usize, usize)> {
    let tag = *buf.get(pos)?;
    let len_byte = *buf.get(pos + 1)?;
    let (content_len, header_len) = if len_byte & 0x80 == 0 {
        (len_byte as usize, 2)
    } else {
        let n = (len_byte & 0x7f) as usize;
        if n == 0 || n > 4 || pos + 2 + n > buf.len() {
            return None;
        }
        let mut l = 0usize;
        for i in 0..n {
            l = (l << 8) | buf[pos + 2 + i] as usize;
        }
        (l, 2 + n)
    };
    let content_start = pos + header_len;
    if content_start.checked_add(content_len)? > buf.len() {
        return None;
    }
    Some((tag, content_start, content_len))
}

/// v7.39 (TLS Phase 2) — the lazily-minted self-signed `localhost` cert used
/// when no operator cert is configured (dev / e2e default).
fn self_signed_cert() -> Result<
    (
        Vec<rustls::pki_types::CertificateDer<'static>>,
        rustls::pki_types::PrivateKeyDer<'static>,
    ),
    String,
> {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_string()])
        .map_err(|e| format!("rcgen: {e}"))?;
    let cert_der = rustls::pki_types::CertificateDer::from(cert.cert.der().to_vec());
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
        rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()),
    );
    Ok((vec![cert_der], key_der))
}

/// v7.39 (TLS Phase 2) — load an operator-supplied PEM cert chain + private key
/// from the SPG_TLS_CERT / SPG_TLS_KEY paths.
fn load_operator_pem(
    cert_path: &str,
    key_path: &str,
) -> Result<
    (
        Vec<rustls::pki_types::CertificateDer<'static>>,
        rustls::pki_types::PrivateKeyDer<'static>,
    ),
    String,
> {
    use rustls::pki_types::pem::PemObject;
    let certs: Vec<rustls::pki_types::CertificateDer<'static>> =
        rustls::pki_types::CertificateDer::pem_file_iter(cert_path)
            .map_err(|e| format!("SPG_TLS_CERT {cert_path:?}: {e}"))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("SPG_TLS_CERT {cert_path:?}: {e}"))?;
    if certs.is_empty() {
        return Err(format!(
            "SPG_TLS_CERT {cert_path:?}: no certificates in file"
        ));
    }
    let key = rustls::pki_types::PrivateKeyDer::from_pem_file(key_path)
        .map_err(|e| format!("SPG_TLS_KEY {key_path:?}: {e}"))?;
    Ok((certs, key))
}

/// v7.17.0 Phase 3.P0-74 — per-session prepared-statement
/// state. `stmt_id` is server-assigned, 1-based; we never
/// recycle slots within one session so a stale id from a
/// long-running connector never lands on a fresh statement.
#[derive(Default)]
struct PreparedState {
    next_id: u32,
    by_id: std::collections::HashMap<u32, PreparedEntry>,
}

struct PreparedEntry {
    /// r1067 — the (type, flags) byte pairs from the last EXECUTE with
    /// new_params_bound_flag=1. MySQL clients (sysbench, connectors)
    /// send types once and set the flag to 0 on every later EXECUTE.
    last_param_types: Vec<(u8, u8)>,
    sql: String,
    /// Output column schemas captured at PREPARE so EXECUTE
    /// returns the same column shape without re-describing.
    columns: Vec<ColumnSchema>,
    /// Number of `$N` / `?` placeholders the SQL declares.
    param_count: u16,
}

/// v7.39 (round 302, V15) — the shared engine keys per-connection state
/// (string-literal dialect, session params, prepared statements, the
/// transaction slot) by a session id. Since round 317 both wires draw
/// that id from the same process-wide allocator (`alloc_conn_id`), so
/// the connection id IS the session key on both — no namespacing needed,
/// and one number identifies the connection everywhere it is reported.
fn command_loop(
    stream: &mut (dyn ReadWrite + '_),
    state: &Arc<ServerState>,
    conn_id: u32,
    user: &str,
    database: String,
    sock: Option<TcpStream>,
    caps: ClientCaps,
) -> std::io::Result<()> {
    // 9.2.0 — this connection's engine handle, for its whole life: its
    // session and transaction live there. Declared first so it is dropped
    // last, after the connection guard has ended the session on it.
    let _handle = crate::handles::for_this_thread(state);
    let session_id = conn_id;
    // Install this connection's session and default it to MySQL string
    // semantics (backslash is an escape). A mysql/mariadb client that
    // never sends `SET sql_mode` must still get MySQL string handling —
    // before this the mysql-wire path ran every query on the shared
    // session 0 under PG's standard_conforming_strings=on rules, so
    // `'\n'` silently arrived as two bytes instead of a newline (V15).
    //
    // v7.39 (round 303, V22) — also allocate this connection's own
    // transaction slot. The mysql-wire path used to run every statement
    // through `engine.execute()` (= IMPLICIT_TX, slot 0), so a second
    // mysql client's `BEGIN` collided with `a transaction is already
    // open`. pgwire has kept per-connection slots since r283; mysql-wire
    // now matches.
    let conn_tx_id = match crate::handles::write(state) {
        Ok(mut engine) => {
            engine.set_current_session(session_id);
            // Sets both axes; see `Engine::set_mysql_wire_session`.
            engine.set_mysql_wire_session();
            // v7.39.2 — the database this client named at handshake, in
            // the same session GUC the PostgreSQL wire has used since
            // v7.39. `DATABASE()` read a constant before this and
            // answered `spg` in all three of MySQL's states: NULL with no
            // database, the handshake name, and the name after `USE`.
            if !database.is_empty() {
                engine.set_session_database(&database);
            }
            // v7.40.11 — the server's own `-c name=value` and the
            // recorded `ALTER DATABASE/ROLE SET`, in PostgreSQL's order
            // of specificity.
            //
            // This host had NEITHER. The db/role defaults have been
            // applied on the pgwire side since v7.39 round 547 and were
            // never wired here, and the boot settings landed in v7.40.11
            // on that same one side — so an operator who set something
            // for the whole deployment got it on one wire and not the
            // other. Seeded through the shared function, after the
            // identity and database this connection just installed.
            engine.apply_server_defaults(&state.boot_gucs, &database, user);
            engine.alloc_tx_id()
        }
        Err(_) => spg_engine::IMPLICIT_TX,
    };

    // v7.39 (round 317, V36) — join the process-wide connection registry,
    // the way a pgwire connection does. Until now a mysql-wire client was
    // invisible: `SHOW PROCESSLIST` answered one hardcoded row and
    // `pg_stat_activity` listed only the pgwire side, so an operator could
    // not see (let alone name) a mysql connection at all.
    let conn_state = Arc::new(crate::ConnState {
        tx_id: conn_tx_id,
        pid: conn_id,
        user: user.to_string(),
        started_at_us: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as i64)
            .unwrap_or(0),
        current_sql: std::sync::RwLock::new(String::new()),
        wait_event: std::sync::atomic::AtomicU8::new(0),
        last_query_start_us: std::sync::atomic::AtomicI64::new(0),
        in_transaction: std::sync::atomic::AtomicBool::new(false),
        application_name: std::sync::RwLock::new(String::new()),
        startup_app_name: String::new(),
        // v7.39 (round 319, V52) — the peer and the database this client
        // named, for SHOW PROCESSLIST's Host / db columns.
        client_addr: sock.as_ref().and_then(|s| s.peer_addr().ok()),
        database: std::sync::RwLock::new(database),
        cancel_secret: crate::pgwire::new_cancel_secret(),
        cancel_flag: std::sync::atomic::AtomicBool::new(false),
        terminate: std::sync::atomic::AtomicBool::new(false),
        sock,
        notify_queue: std::sync::Mutex::new(Vec::new()),
        tx_unlogged: std::sync::atomic::AtomicBool::new(false),
        wal_session_open: std::sync::atomic::AtomicBool::new(false),
        tx_logged: std::sync::atomic::AtomicBool::new(false),
        tx_wrote: std::sync::atomic::AtomicBool::new(false),
    });
    // Stamp the id into the thread slot `pg_backend_pid()` /
    // `CONNECTION_ID()` read during evaluation on this thread.
    crate::set_conn(&conn_state);
    if let Ok(mut conns) = state.connections.write() {
        conns.push(Arc::clone(&conn_state));
    }
    crate::backend_count_incr();

    // RAII so a panicking connection thread cannot leave a dead entry in
    // the registry (it would be reported by `SHOW PROCESSLIST` /
    // `pg_stat_activity` forever) nor a transaction slot open.
    struct ConnGuard<'a> {
        state: &'a Arc<ServerState>,
        conn: Arc<crate::ConnState>,
        session_id: u32,
        conn_tx_id: spg_engine::TxId,
    }
    impl Drop for ConnGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut conns) = self.state.connections.write() {
                conns.retain(|x| !Arc::ptr_eq(x, &self.conn));
            }
            crate::backend_count_decr();
            // Roll back a transaction the client left open, then drop this
            // session's parked state + advisory locks — matching pgwire's
            // disconnect cleanup (rollback then end_session on backend exit).
            if let Ok(mut engine) = crate::handles::write(self.state) {
                if engine.is_tx_open(self.conn_tx_id) {
                    let _ = engine.execute_in("ROLLBACK", self.conn_tx_id);
                }
                crate::wal_session::log_session_end(self.state, &self.conn);
                engine.end_session(self.session_id);
            }
        }
    }
    let _guard = ConnGuard {
        state,
        conn: Arc::clone(&conn_state),
        session_id,
        conn_tx_id,
    };

    run_command_loop(stream, state, session_id, conn_tx_id, &conn_state, caps)
}

fn run_command_loop(
    stream: &mut (dyn ReadWrite + '_),
    state: &Arc<ServerState>,
    session_id: u32,
    conn_tx_id: spg_engine::TxId,
    conn_state: &Arc<crate::ConnState>,
    caps: ClientCaps,
) -> std::io::Result<()> {
    let mut prepared = PreparedState::default();
    // v7.39 (round 331, V50) — this connection's `autocommit`. MariaDB
    // starts every session with it ON; `SET autocommit=0` makes the
    // connection accumulate changes until COMMIT / ROLLBACK.
    let mut autocommit = true;
    loop {
        // v7.39 (round 318, V51) — `KILL CONNECTION` on this connection.
        // Measured against MariaDB 11: a killed connection is simply
        // dropped — the victim gets no ERR packet, its client reports a
        // transport error. So close, don't write. (The killer's own
        // connection reaches here right after being told 1927.)
        if conn_state
            .terminate
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(());
        }
        let (seqno_in, payload) = match read_packet(stream) {
            Ok(t) => t,
            // Client closed the connection — normal exit.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        if payload.is_empty() {
            return write_packet(
                stream,
                seqno_in.wrapping_add(1),
                &encode_err_packet(1064, "42000", "empty command packet"),
            );
        }
        let cmd = payload[0];
        let reply_seqno = seqno_in.wrapping_add(1);
        match cmd {
            CMD_QUIT => return Ok(()),
            CMD_QUERY => {
                let sql = std::str::from_utf8(&payload[1..]).unwrap_or("").to_string();
                handle_com_query(
                    stream,
                    state,
                    &sql,
                    reply_seqno,
                    session_id,
                    conn_tx_id,
                    conn_state,
                    &mut autocommit,
                    caps,
                )?;
            }
            CMD_PING => {
                // Single OK packet, no body — what mysqladmin
                // ping expects. It carries the transaction bit too;
                // measured against MariaDB, a PING inside a block
                // answers IN_TRANS.
                write_packet(
                    stream,
                    reply_seqno,
                    &encode_ok_packet(tx_status(state, conn_tx_id, autocommit)),
                )?;
            }
            CMD_INIT_DB => {
                // SPG runs in single-database mode. mysql clients
                // issue COM_INIT_DB after `USE <db>`; we accept
                // any non-empty name with OK so the client can
                // proceed. Empty name → 1049 unknown database.
                let db_name = std::str::from_utf8(&payload[1..]).unwrap_or("").trim();
                if db_name.is_empty() {
                    write_packet(
                        stream,
                        reply_seqno,
                        &encode_err_packet(1049, "42000", "Unknown database (empty name)"),
                    )?;
                } else {
                    // v7.39 (round 319, V52) — remember which database the
                    // client switched to, so SHOW PROCESSLIST's `db` names
                    // it (MariaDB reports the selected database there).
                    if let Ok(mut g) = conn_state.database.write() {
                        g.clear();
                        g.push_str(db_name);
                    }
                    // v7.39.2 — and where `DATABASE()` reads it. A client
                    // that switches with COM_INIT_DB rather than a `USE`
                    // query goes through here and nowhere else.
                    if let Ok(mut engine) = crate::handles::write(state) {
                        engine.set_current_session(session_id);
                        engine.set_session_database(db_name);
                    }
                    write_packet(
                        stream,
                        reply_seqno,
                        &encode_ok_packet(tx_status(state, conn_tx_id, autocommit)),
                    )?;
                }
            }
            CMD_FIELD_LIST => {
                handle_com_field_list(stream, state, &payload[1..], reply_seqno, caps)?;
            }
            CMD_STMT_PREPARE => {
                let sql = std::str::from_utf8(&payload[1..]).unwrap_or("").to_string();
                handle_com_stmt_prepare(
                    stream,
                    state,
                    &mut prepared,
                    &sql,
                    reply_seqno,
                    session_id,
                    conn_tx_id,
                    autocommit,
                    caps,
                )?;
            }
            CMD_STMT_EXECUTE => {
                handle_com_stmt_execute(
                    stream,
                    state,
                    &mut prepared,
                    &payload[1..],
                    reply_seqno,
                    session_id,
                    conn_tx_id,
                    conn_state,
                    autocommit,
                    caps,
                )?;
            }
            CMD_STMT_CLOSE => {
                // COM_STMT_CLOSE has no response — server just
                // forgets the statement. Stale ids are ignored.
                if payload.len() >= 5 {
                    let id = u32::from_le_bytes(payload[1..5].try_into().unwrap());
                    prepared.by_id.remove(&id);
                }
            }
            CMD_STMT_RESET => {
                // COM_STMT_RESET: clear long-data buffers. SPG
                // doesn't support COM_STMT_SEND_LONG_DATA yet, so
                // this is effectively a no-op — but we still
                // reply OK so the client doesn't error.
                write_packet(
                    stream,
                    reply_seqno,
                    &encode_ok_packet(tx_status(state, conn_tx_id, autocommit)),
                )?;
            }
            _ => {
                // Unknown command. P0-74 / P0-75 add binary-protocol
                // commands (STMT_PREPARE / EXECUTE / RESET / CLOSE,
                // PING / INIT_DB / FIELD_LIST). Until then surface
                // a structured error.
                write_packet(
                    stream,
                    reply_seqno,
                    &encode_err_packet(
                        1047,
                        "08S01",
                        &format!(
                            "unknown MySQL command 0x{cmd:02x} (Segment G follow-ons land in P0-74/75)"
                        ),
                    ),
                )?;
            }
        }
    }
}

// ---- COM_QUERY handler --------------------------------------

pub(crate) const CMD_QUIT: u8 = 0x01;
/// v7.17.0 Phase 3.P0-75 — `USE <db>` from the mysql CLI. SPG
/// is single-database; we accept the command for compatibility
/// but the payload (target database name) doesn't change state.
pub(crate) const CMD_INIT_DB: u8 = 0x02;
pub(crate) const CMD_QUERY: u8 = 0x03;
/// v7.17.0 Phase 3.P0-75 — `mysqldump --opt` issues this for
/// every table to learn the column shape ahead of `SELECT * …`.
pub(crate) const CMD_FIELD_LIST: u8 = 0x04;
/// v7.17.0 Phase 3.P0-75 — `mysqladmin ping` / connector keepalive.
pub(crate) const CMD_PING: u8 = 0x0e;
/// v7.17.0 Phase 3.P0-74 — binary prepared protocol.
pub(crate) const CMD_STMT_PREPARE: u8 = 0x16;
pub(crate) const CMD_STMT_EXECUTE: u8 = 0x17;
pub(crate) const CMD_STMT_CLOSE: u8 = 0x19;
pub(crate) const CMD_STMT_RESET: u8 = 0x1a;

fn now_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

/// v7.39 (round 318, V51) — map an engine error to the MySQL errno +
/// SQLSTATE pair a mysql/MariaDB client expects. Everything still falls
/// back to 1064 / 42000 (parse / unsupported), which is what the whole
/// surface used to answer; the typed connection-control errors carry
/// MariaDB's own codes, measured against MariaDB 11:
///   * `KILL <unknown id>` → `ERROR 1094 (HY000) Unknown thread id: N`
///   * `KILL <own id>`     → `ERROR 1927 (70100) Connection was killed`
/// v7.39.2 — `db` is the session's current database, which MySQL puts
/// in its unknown-function sentence: `FUNCTION testdb.nosuchfn does not
/// exist` (measured on 9.7.2, and it qualifies an explicitly-qualified
/// call with the schema written).
/// v7.39.3 — MySQL's own sentence for a syntax error.
///
/// Measured on 9.7.2, and it is one sentence with two variables:
///
///     You have an error in your SQL syntax; check the manual that
///     corresponds to your MySQL server version for the right syntax to
///     use near '<the rest of the statement>' at line <N>
///
/// The snippet is the source from the failing token onward, cut at 80
/// characters (measured with a padded alias), and the line is the
/// 1-based line the token sits on within the statement. SPG answered its
/// own `syntax error at or near "x"` here, which is PostgreSQL's shape
/// with MySQL's errno on it: a client or a test matching what MySQL says
/// found nothing, and every MySQL syntax error looked like a different
/// product's.
fn mysql_syntax_error_text(sql: &str, token_pos: usize) -> String {
    // The lexer has to be asked in the dialect the statement was parsed
    // in, or the token index maps to the wrong byte.
    let dialect = spg_sql::lexer::Dialect {
        backslash_escapes: true,
        double_quoted_identifiers: false,
        speaks_mysql: true,
    };
    let skip = spg_sql::parser::syntax_error_position(sql, dialect, token_pos)
        .unwrap_or(1)
        .saturating_sub(1);
    let rest: String = sql.chars().skip(skip).collect();
    // MySQL does not carry the statement terminator into the snippet.
    let rest = rest.trim_end().trim_end_matches(';').trim_end();
    let snippet: String = rest.chars().take(80).collect();
    let line = sql.chars().take(skip).filter(|c| *c == '\n').count() + 1;
    format!(
        "You have an error in your SQL syntax; check the manual that \
         corresponds to your MySQL server version for the right syntax \
         to use near '{snippet}' at line {line}"
    )
}

/// MySQL's words for a unique-constraint violation, from the sentence
/// PostgreSQL uses for the same event.
///
/// PostgreSQL names the CONSTRAINT and lists the key columns beside
/// their values; MySQL names the INDEX and joins the values with `-`:
///
/// ```text
///   PG   duplicate key value violates unique constraint "dk_pkey"
///          on table "dk" DETAIL: Key (a, b)=(1, x) already exists.
///   My   Duplicate entry '1-x' for key 'dk.PRIMARY'
/// ```
///
/// MySQL calls every primary-key index `PRIMARY`, whatever the
/// constraint was named. SPG generates `<table>_pkey` for an UNNAMED
/// primary key, which is what this reads. A primary key declared with
/// `CONSTRAINT pk_dk PRIMARY KEY (…)` therefore still reports
/// `dk.pk_dk` where MySQL 9.7.2 reports `dk.PRIMARY` (measured) — the
/// constraint's own name is all that survives into the sentence, and
/// telling the two apart needs the catalog, which is not in reach here.
fn mysql_duplicate_entry_text(pg: &str) -> String {
    let quoted = |after: &str| -> Option<String> {
        let at = pg.find(after)? + after.len();
        let rest = &pg[at..];
        let open = rest.find('"')? + 1;
        let close = rest[open..].find('"')? + open;
        Some(rest[open..close].to_string())
    };
    let Some(conname) = quoted("unique constraint ") else {
        return pg.to_string();
    };
    let table = quoted("on table ").unwrap_or_default();
    let key = if conname == format!("{table}_pkey") {
        "PRIMARY".to_string()
    } else {
        conname
    };
    // `DETAIL: Key (a, b)=(1, x) already exists.` — the values are what
    // MySQL quotes, joined with `-`.
    let values = pg
        .split_once(")=(")
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(vals, _)| vals.split(", ").collect::<Vec<_>>().join("-"))
        .unwrap_or_default();
    format!("Duplicate entry '{values}' for key '{table}.{key}'")
}

fn mysql_error_parts(
    e: &spg_engine::EngineError,
    db: &str,
    sql: &str,
) -> (u16, &'static str, String) {
    let (errno, sqlstate, msg) = mysql_error_parts_inner(e, db, sql);
    // v7.40.0 — MySQL has no HINT. PostgreSQL appends one on its own
    // line and SPG carried it, verbatim, into a MySQL error packet:
    //
    //   ERROR 1064 (42000): date/time field value out of range: "2020-99-99"
    //   HINT:  Perhaps you need a different "DateStyle" setting.
    //
    // A client rendering that shows a second line naming a PostgreSQL
    // GUC. Every message that reaches this wire loses the tail, so a
    // future error that grows one cannot leak it either.
    let msg = msg
        .split_once("\nHINT:")
        .map_or(msg.as_str(), |(head, _)| head)
        .to_string();
    (errno, sqlstate, msg)
}

fn mysql_error_parts_inner(
    e: &spg_engine::EngineError,
    db: &str,
    sql: &str,
) -> (u16, &'static str, String) {
    match e {
        // v7.39.3 — a parse error gets MySQL's own sentence, not
        // PostgreSQL's with a MySQL errno stapled on.
        spg_engine::EngineError::Parse(p) => {
            (1064, "42000", mysql_syntax_error_text(sql, p.token_pos))
        }
        spg_engine::EngineError::UnknownThreadId(_) => (1094, "HY000", e.to_string()),
        spg_engine::EngineError::ConnectionKilled => (1927, "70100", e.to_string()),
        // Measured: a MariaDB statement stopped by `KILL QUERY` reports
        // `ERROR 1317 (70100) Query execution was interrupted` — its own
        // wording, not the engine's internal cancel text.
        spg_engine::EngineError::Cancelled => {
            (1317, "70100", "Query execution was interrupted".to_string())
        }
        // v7.39 (round 429) — every OTHER error used to answer 1064 / 42000,
        // MySQL's SYNTAX ERROR. Clients branch on errno — a duplicate key
        // (1062) drives upsert fallbacks, "table already exists" (1050)
        // makes a migration idempotent, "cannot be null" (1048) and "table
        // doesn't exist" (1146) drive their own paths — so reporting every
        // one of them as a syntax error sent all of that logic down the
        // wrong branch.
        //
        // The classification itself is NOT duplicated: pgwire already sorts
        // the engine's errors into PG SQLSTATEs and is tested on it, so the
        // MySQL errno is derived from that one answer. The two protocols
        // disagree on spelling, never on which failure it was.
        // v7.40.0 — the MySQL corpus's first run found PostgreSQL
        // SENTENCES riding on correct MySQL errnos. The number is what a
        // driver branches on and it was already right; the words are
        // what a person reads, and they named another product.
        //
        // Measured on MySQL 9.7.2, same statements:
        //   ERROR 1062 (23000): Duplicate entry '1-x' for key 'dk.PRIMARY'
        //   ERROR 1062 (23000): Duplicate entry '5' for key 'dk.uq_c'
        //   ERROR 1050 (42S01): Table 'mc_t' already exists
        // against SPG 7.39.13's
        //   duplicate key value violates unique constraint "dk_pkey"
        //     on table "dk" DETAIL: Key (a, b)=(1, x) already exists.
        //   relation "mc_t" already exists
        // v7.40.0 — the engine words this one itself when the session is
        // MySQL, because only it knows whether the constraint is the
        // primary key. This arm carries the number and the SQLSTATE.
        spg_engine::EngineError::Unsupported(m) if m.starts_with("Duplicate entry '") => {
            (1062, "23000", m.clone())
        }
        // The PostgreSQL sentence still reaches here from any path that
        // raises it without the dialect in hand. Parsing it recovers
        // everything except a NAMED primary key, which reads as a unique.
        spg_engine::EngineError::Unsupported(m)
            if m.starts_with("duplicate key value violates unique constraint ") =>
        {
            (1062, "23000", mysql_duplicate_entry_text(m))
        }
        // Likewise: the engine writes MySQL's datetime sentence at the
        // INSERT site, where the column and the row are known.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("Incorrect datetime value: ") =>
        {
            (1292, "22007", detail.clone())
        }
        // v7.40.11 — a write inside a read-only transaction. MySQL
        // 9.7.2: `ERROR 1792 (25006) Cannot execute statement in a READ
        // ONLY transaction.` (measured); the engine words it
        // PostgreSQL's way, naming the verb.
        spg_engine::EngineError::Unsupported(m)
            if m.starts_with("cannot execute ") && m.ends_with(" in a read-only transaction") =>
        {
            (
                1792,
                "25006",
                "Cannot execute statement in a READ ONLY transaction.".to_string(),
            )
        }
        // v7.40.11 — `SET <name> = NULL`. MySQL 9.7.2 answers
        // `ERROR 1231 (42000) Variable 'sql_mode' can't be set to the
        // value of 'NULL'` (measured); this reached the wire as 1064, a
        // SYNTAX error, which is not what happened. The engine words it,
        // because only it knows the name.
        spg_engine::EngineError::Unsupported(m)
            if m.starts_with("Variable '")
                && m.ends_with("can't be set to the value of 'NULL'") =>
        {
            (1231, "42000", m.clone())
        }
        spg_engine::EngineError::Storage(spg_storage::StorageError::DuplicateTable { name }) => {
            (1050, "42S01", format!("Table '{name}' already exists"))
        }
        // `DROP TABLE` on a table that is not there. MySQL uses a
        // DIFFERENT number for the DROP than for a read — 1051
        // `Unknown table` against 1146 `Table … doesn't exist`
        // (measured on 9.7.2, both at SQLSTATE 42S02) — and SPG
        // answered 1146 for both, with PostgreSQL's sentence. This is
        // the only site in the engine that words it this way, so the
        // prefix cannot collect a read's error by accident.
        spg_engine::EngineError::Unsupported(m)
            if m.starts_with("table \"") && m.ends_with("\" does not exist") =>
        {
            let name = m
                .trim_start_matches("table \"")
                .trim_end_matches("\" does not exist");
            (1051, "42S02", format!("Unknown table '{db}.{name}'"))
        }
        // v7.40.0 — a set operation whose arms have different column
        // counts. MySQL 9.7.2: `ERROR 1222 (21000) The used SELECT
        // statements have a different number of columns`. SPG answered
        // 1064 — a PARSE error, which is not what happened — carrying
        // PostgreSQL's sentence.
        spg_engine::EngineError::Unsupported(m)
            if m.ends_with("query must have the same number of columns") =>
        {
            (
                1222,
                "21000",
                "The used SELECT statements have a different number of columns".to_string(),
            )
        }
        // A date or time literal outside the calendar. MySQL 9.7.2:
        // `ERROR 1292 (22007) Incorrect datetime value: '2020-99-99'
        // for column 'made' at row 1`; SPG answered 1064 — a PARSE
        // error, which is not what happened — with PostgreSQL's
        // sentence and its `HINT:` line. The column and row are not in
        // reach at this layer, so the sentence stops before them.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("date/time field value out of range: ") =>
        {
            let v = detail
                .lines()
                .next()
                .unwrap_or(detail)
                .trim_start_matches("date/time field value out of range: ")
                .trim_matches('"');
            (1292, "22007", format!("Incorrect datetime value: '{v}'"))
        }
        // v7.39 — the one place the rule above cannot apply. A storage
        // engine is a MySQL-only concept and PostgreSQL has no SQLSTATE to
        // sort it into, so there is no single answer to derive this from.
        // Measured on MySQL 9.7.2: `ERROR 1286 (42000) Unknown storage
        // engine 'NONSUCH'`.
        spg_engine::EngineError::Unsupported(m) if m.starts_with("Unknown storage engine") => {
            (1286, "42000", m.clone())
        }
        // v7.39.2 — a column named twice. The engine words it as MySQL
        // 9.7.2 does when the session is MySQL; this carries the errno
        // and SQLSTATE that go with those words.
        spg_engine::EngineError::Unsupported(m) if m.starts_with("Duplicate column name ") => {
            (1060, "42S21", m.clone())
        }
        // v7.39.2 — an INSERT whose value count does not match its column
        // count. MySQL 9.7.2: `ERROR 1136 (21S01) Column count doesn't
        // match value count at row 1`, one sentence for both directions;
        // SPG carries PostgreSQL's two, which say which way round it is
        // and are what the PG wire keeps. This is the one place the
        // dialect is certain, so the MySQL sentence is written here
        // rather than threaded through the free function that raises it.
        spg_engine::EngineError::Unsupported(m) if m.starts_with("INSERT has more ") => (
            1136,
            "21S01",
            "Column count doesn't match value count at row 1".to_string(),
        ),
        // v7.39.2 — an unknown `@@variable`. The engine already words it
        // as MySQL does; only the number was wrong, and 1064 says the
        // statement would not parse, which is not what happened.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("Unknown system variable ") =>
        {
            (1193, "HY000", detail.clone())
        }
        // v7.39.2 — a function that does not resolve. MySQL 9.7.2 numbers
        // it 1305 (`FUNCTION bench.nosuchfunc does not exist`); SPG keeps
        // its own sentence, which names the ARGUMENT TYPES and so says
        // more about why nothing matched — the same choice the
        // ONLY_FULL_GROUP_BY arm below makes.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("function ") && detail.ends_with(" does not exist") =>
        {
            // v7.39.2 — MySQL's own sentence. The comment here used to
            // say SPG keeps its own because it "names the argument types
            // and so says more about why nothing matched" — which is a
            // reason to prefer SPG's answer over the one the client
            // asked for. Measured on 9.7.2: `FUNCTION testdb.nosuchfn
            // does not exist`, upper-case FUNCTION, schema-qualified,
            // no types. An already-qualified call keeps the schema it
            // was written with.
            let bare = detail
                .trim_start_matches("function ")
                .split('(')
                .next()
                .unwrap_or("")
                .trim();
            // A session that never named a database still has one:
            // SPG serves a single database under whatever name, and
            // `spg` is what it answers to by default. MySQL refuses the
            // statement outright there (1046, "No database selected"),
            // which SPG has no reason to copy.
            let shown = if bare.contains('.') {
                bare.to_string()
            } else if db.is_empty() {
                format!("spg.{bare}")
            } else {
                format!("{db}.{bare}")
            };
            (1305, "42000", format!("FUNCTION {shown} does not exist"))
        }
        // v7.39.2 — a collation name MySQL does not have. The engine
        // words it as MySQL 9.7.2 does when the session is MySQL
        // (`Unknown collation: 'nosuch_ci'`); this carries its errno.
        // The PostgreSQL wording never reaches here, so the prefix
        // cannot match a PG session's message by accident.
        spg_engine::EngineError::Unsupported(m) if m.starts_with("Unknown collation: ") => {
            (1273, "HY000", m.clone())
        }
        // v7.39.2 — ONLY_FULL_GROUP_BY. The engine answers PostgreSQL's
        // sentence for it, which is the rule SPG enforces; MySQL 9.7.2
        // words it differently and numbers it 1055
        // (ER_WRONG_FIELD_WITH_GROUP), and the number is what a driver
        // branches on. It read 1064 here — a PARSE error — which is
        // what an unmapped message falls back to and is wrong about
        // what happened.
        // v7.39.2 — a qualifier that names no source. PostgreSQL names the
        // missing TABLE (`missing FROM-clause entry for table "zz"`) and
        // SPG numbered it 1146, which a driver reads as "that table is
        // gone". MySQL 9.7.2 names the whole reference and numbers it a
        // COLUMN error: `Unknown column 'zz.a' in 'where clause'`,
        // measured. The clause is `'field list'` here because the check
        // that knows the clause deliberately lets an unknown qualifier
        // through — a correlated subquery's outer alias is unknown at the
        // inner level and refusing it would be a worse defect.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::UnknownQualifier {
            qualifier,
            column,
            ..
        }) => {
            if column == "*" {
                // `zz.*` names no column, and MySQL 9.7.2 calls that a
                // TABLE error: `ERROR 1051 (42S02) Unknown table 'zz'`.
                // Measured — the same reference without the star is a
                // COLUMN error, and the two carry different numbers.
                (1051, "42S02", format!("Unknown table '{qualifier}'"))
            } else {
                (
                    1054,
                    "42S22",
                    format!("Unknown column '{qualifier}.{column}' in 'field list'"),
                )
            }
        }
        // v7.39.2 — an unknown column with no clause attached is MySQL's
        // `'field list'`: the projection, an UPDATE's SET list and an
        // INSERT's target columns all say that on 9.7.2, measured, and
        // all three raise PostgreSQL's clause-free sentence here.
        //
        // The clause-bearing sentences are produced by the SELECT
        // validator, which is the only place the clause is still known,
        // and they arrive as TypeMismatch (below) rather than as this.
        // A predicate over a JOIN still reaches here without one and is
        // therefore labelled `'field list'` where MySQL would say
        // `'where clause'` — the number, the SQLSTATE and the column
        // name are right, the clause is not, and that is recorded.
        // v7.39.2 — a built-in called with the wrong NUMBER of
        // arguments. MySQL 9.7.2 numbers this 1582 and words it without
        // types, and it is a DIFFERENT number from 1305, which is the
        // one for a name MySQL does not know — PostgreSQL gives both
        // the same sentence, so only a distinct variant can tell them
        // apart here. Measured: `SELECT LOWER()` and `SELECT LOWER(1,2)`
        // both answer 1582.
        // v7.39.3 — a value wider than a column's declared width. MySQL
        // 9.7.2 numbers it 1264 / 22003; SPG's TypeMismatch fell to the
        // unmapped 1064, which reads as a PARSE error and is wrong about
        // what happened.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("Out of range value for column ") =>
        {
            (1264, "22003", detail.clone())
        }
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::WrongArity { name, .. }) => (
            1582,
            "42000",
            format!(
                "Incorrect parameter count in the call to native function '{}'",
                name.to_uppercase()
            ),
        ),
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::ColumnNotFound {
            name, ..
        }) => (
            1054,
            "42S22",
            format!("Unknown column '{name}' in 'field list'"),
        ),
        // v7.39.2 — the qualified twin. A MySQL session takes the
        // clause-naming path above rather than raising this, so nothing
        // reaches here today; mapping it anyway is what keeps a future
        // raise site from arriving as an unclassified error.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::QualifiedColumnNotFound {
            qualifier,
            column,
            ..
        }) => (
            1054,
            "42S22",
            format!("Unknown column '{qualifier}.{column}' in 'field list'"),
        ),
        // The tail matters: `column "a" of relation "t" ALREADY EXISTS` is
        // the duplicate-column error (1060), and the first version of this
        // arm matched it on the prefix alone and renumbered it 1054. The
        // pin round 429 wrote for that errno said so.
        spg_engine::EngineError::Unsupported(m)
            if m.starts_with("column \"")
                && m.contains("\" of relation \"")
                && m.ends_with("does not exist") =>
        {
            let col = m.split('"').nth(1).unwrap_or_default().to_string();
            (
                1054,
                "42S22",
                format!("Unknown column '{col}' in 'field list'"),
            )
        }
        // v7.39.2 — a column name that matches more than one source.
        // MySQL 9.7.2: `ERROR 1052 (23000) Column 'a' in field list is
        // ambiguous`; SPG carries PostgreSQL's `column reference "a" is
        // ambiguous`, which the PG wire keeps, and answered 1064 here —
        // a parse error, which is not what happened.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("column reference \"") && detail.ends_with("\" is ambiguous") =>
        {
            let col = detail.split('"').nth(1).unwrap_or_default().to_string();
            (
                1052,
                "23000",
                format!("Column '{col}' in field list is ambiguous"),
            )
        }
        // v7.39.2 — an unknown column, worded and numbered as MySQL does.
        // The engine names the CLAUSE (`in 'where clause'`), which is
        // what 9.7.2 does and what PostgreSQL does not; the errno that
        // goes with those words is 1054 / 42S22, the same pair the PG
        // SQLSTATE already maps to.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("Unknown column '") =>
        {
            (1054, "42S22", detail.clone())
        }
        // v7.39.2 — the same failure reached through an EXPRESSION
        // (`SELECT 'a' COLLATE nosuch_ci`) rather than a declaration.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("Unknown collation: ") =>
        {
            (1273, "HY000", detail.clone())
        }
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.contains("must appear in the GROUP BY clause") =>
        {
            // The DETAIL, not the whole error: `EngineError`'s Display
            // prefixes `eval: ` and `EvalError`'s adds `type mismatch: `,
            // and the first draft of this arm sent both of those down
            // the wire. Those are SPG's own classification of the fault,
            // which no client asked for and neither engine emits — the
            // PG side already sends the sentence alone.
            (1055, "42000", detail.clone())
        }
        // v7.39.2 — MySQL's own two sentences for the same rule. The
        // aggregated-query-without-GROUP-BY one is errno 1140
        // (ER_MIX_OF_GROUP_FUNC_AND_FIELDS), NOT 1055, and a driver
        // branches on the number: SPG answered 1055 to both.
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.starts_with("In aggregated query without GROUP BY") =>
        {
            (1140, "42000", detail.clone())
        }
        spg_engine::EngineError::Eval(spg_engine::eval::EvalError::TypeMismatch { detail })
            if detail.contains("is not in GROUP BY clause and contains nonaggregated column") =>
        {
            (1055, "42000", detail.clone())
        }
        spg_engine::EngineError::Unsupported(m)
            if m.contains("must appear in the GROUP BY clause") =>
        {
            (1055, "42000", m.clone())
        }
        // v7.39 — the strict-mode value-fitting refusals. The engine
        // words these exactly as MySQL 9.7.2 does, and each wording
        // belongs to one errno; measured, with `sql_mode` set both ways:
        //
        //   Out of range value for column 'n' at row 1   1264 (22003)
        //   Data too long for column 'c' at row 1        1406 (22001)
        //   Incorrect integer value: 'abc' for column…   1366 (HY000)
        //   Data truncated for column 'i' at row 1       1265 (01000)
        //   Field 'i' doesn't have a default value       1364 (HY000)
        //
        // Derived from the message rather than from a PG SQLSTATE
        // because PostgreSQL draws the lines elsewhere: it has one
        // `22003` where MySQL distinguishes a column that will not hold
        // the value (1264) from an arithmetic result that overflowed
        // (1690), and it says nothing at all about which COLUMN failed.
        spg_engine::EngineError::Unsupported(m)
            if m.starts_with("Out of range value for column") =>
        {
            (1264, "22003", m.clone())
        }
        spg_engine::EngineError::Unsupported(m) if m.starts_with("Data too long for column") => {
            (1406, "22001", m.clone())
        }
        spg_engine::EngineError::Unsupported(m) if m.starts_with("Incorrect integer value:") => {
            (1366, "HY000", m.clone())
        }
        spg_engine::EngineError::Unsupported(m) if m.starts_with("Data truncated for column") => {
            (1265, "01000", m.clone())
        }
        _ => {
            let (pg_state, msg) = crate::pgwire::engine_error_to_wire(e);
            let msg = crate::strip_internal_error_prefixes(&msg).to_string();
            // v7.39.7 — an index this table does not have.
            //
            // PostgreSQL calls a missing index 42704 UNDEFINED_OBJECT,
            // which is right for it and covers missing types, text
            // search configurations and operator classes too — none of
            // which MySQL would number the same way. So this is matched
            // on the message rather than added to the SQLSTATE table.
            //
            // Measured on MySQL 9.7.2, both for an index on ANOTHER
            // table and for a name no table has: `ERROR 1091 (42000)
            // Can't DROP 'ix'; check that column/key exists`. It read
            // 1064 here, which a driver takes for a syntax error.
            if pg_state == "42704"
                && let Some(name) = msg
                    .strip_prefix("index \"")
                    .and_then(|r| r.strip_suffix("\" does not exist"))
            {
                return (
                    1091,
                    "42000",
                    format!("Can't DROP '{name}'; check that column/key exists"),
                );
            }
            // v7.39.9 — a charset SPG cannot represent. MySQL numbers it
            // 1115, measured: `ERROR 1115 (42000) Unknown character
            // set: 'nosuchcs'`. It fell to 1064, a syntax error.
            if msg.starts_with("Unknown character set: ") {
                return (1115, "42000", msg);
            }
            // v7.39.9 — a key the table does not have, which is a
            // DIFFERENT failure from one that cannot be dropped.
            // Measured on 9.7.2: `ALTER TABLE m1 RENAME INDEX k_none TO
            // k_new` answers `ERROR 1176 (42000) Key 'k_none' doesn't
            // exist in table 'm1'`, where `DROP INDEX k_none ON m1`
            // answers 1091. Two spellings, two numbers, and a client
            // branching on them can tell "rename what is not there"
            // from "cannot drop".
            if msg.starts_with("Key '") && msg.contains("doesn't exist in table") {
                return (1176, "42000", msg);
            }
            // v7.39.7 — and a missing TABLE gets MySQL's sentence, not
            // PostgreSQL's under MySQL's number.
            //
            // The errno has been right since v7.39 (round 429): 1146,
            // which is what a client branches on. The words were still
            // PostgreSQL's — `relation "t" does not exist` — on every
            // statement, measured on the published image against MySQL
            // 9.7.2 for SELECT, INSERT, ALTER TABLE and DROP INDEX
            // alike. MySQL prefixes its database: `Table
            // 'bench.nosuchtable' doesn't exist`, and `DATABASE()`
            // already answers `bench` here, so the two agree on which
            // database it is.
            if pg_state == "42P01"
                && let Some(name) = msg
                    .strip_prefix("relation \"")
                    .and_then(|r| r.strip_suffix("\" does not exist"))
            {
                return (
                    1146,
                    "42S02",
                    if db.is_empty() {
                        format!("Table '{name}' doesn't exist")
                    } else {
                        format!("Table '{db}.{name}' doesn't exist")
                    },
                );
            }
            // 9.2.0 — the three ways a row-lock wait ends in failure, in
            // MySQL 9.7.2's words (measured): a deadlock, a wait that ran
            // out of `innodb_lock_wait_timeout`, and NOWAIT. They carried
            // 1064, a syntax error, so a client never retried.
            if pg_state == "40P01" {
                return (
                    1213,
                    "40001",
                    "Deadlock found when trying to get lock; try restarting transaction".into(),
                );
            }
            if pg_state == "55P03" && msg.contains("lock timeout") {
                return (
                    1205,
                    "HY000",
                    "Lock wait timeout exceeded; try restarting transaction".into(),
                );
            }
            if pg_state == "55P03" {
                return (
                    3572,
                    "HY000",
                    "Statement aborted because lock(s) could not be acquired immediately and NOWAIT is set.".into(),
                );
            }
            let (errno, my_state) = mysql_code_for_sqlstate(&pg_state);
            (errno, my_state, msg)
        }
    }
}

/// v7.39 (round 429) — PG SQLSTATE → the MySQL errno + SQLSTATE a
/// mysql/MariaDB client expects. Every pair measured against MariaDB 11:
///
/// | failure              | PG    | MariaDB              |
/// |----------------------|-------|----------------------|
/// | duplicate key        | 23505 | 1062 (23000)         |
/// | NOT NULL violation   | 23502 | 1048 (23000)         |
/// | foreign key          | 23503 | 1452 (23000)         |
/// | CHECK violation      | 23514 | 4025 (23000)         |
/// | value too long       | 22001 | 1406 (22001)         |
/// | unknown column       | 42703 | 1054 (42S22)         |
/// | unknown table        | 42P01 | 1146 (42S02)         |
/// | table already exists | 42P07 | 1050 (42S01)         |
/// | duplicate column     | 42701 | 1060 (42S21)         |
/// | division by zero     | 22012 | 1365 (22012)         |
///
/// Anything unclassified keeps the historical 1064 / 42000.
fn mysql_code_for_sqlstate(pg_state: &str) -> (u16, &'static str) {
    match pg_state {
        "23505" => (1062, "23000"),
        "23502" => (1048, "23000"),
        "23503" => (1452, "23000"),
        "23514" => (4025, "23000"),
        "22001" => (1406, "22001"),
        "42703" => (1054, "42S22"),
        // MariaDB spells a missing table on DROP as 1051 and everywhere else
        // as 1146; both carry 42S02, which is what a client branches on.
        "42P01" => (1146, "42S02"),
        "42P07" => (1050, "42S01"),
        "42701" => (1060, "42S21"),
        "22012" => (1365, "22012"),
        // v7.39 (round 467) — MariaDB's 1690 for an arithmetic result
        // outside BIGINT UNSIGNED. Measured: `ERROR 1690 (22003)`.
        "22003" => (1690, "22003"),
        // v7.39 (round 470) — a strict session refusing an OMITTED column
        // with no default. Measured: `ERROR 1364 (HY000)`, distinct from
        // the 1048 an explicit NULL gets.
        "HY000" => (1364, "HY000"),
        _ => (1064, "42000"),
    }
}

/// v7.39 (round 331, V50) — `SET autocommit = 0 | 1` (also `OFF` / `ON` /
/// `TRUE` / `FALSE`, which MariaDB accepts). `None` when the statement is
/// something else.
fn parse_set_autocommit(sql: &str) -> Option<bool> {
    let t = sql.trim().trim_end_matches(';').trim();
    let rest = t.strip_prefix("SET ").or_else(|| t.strip_prefix("set "))?;
    let rest = rest.trim();
    let rest = rest
        .strip_prefix("SESSION ")
        .or_else(|| rest.strip_prefix("session "))
        .unwrap_or(rest);
    let (name, value) = rest.split_once('=')?;
    if !name.trim().eq_ignore_ascii_case("autocommit") {
        return None;
    }
    match value
        .trim()
        .trim_matches('\'')
        .to_ascii_lowercase()
        .as_str()
    {
        "0" | "off" | "false" => Some(false),
        "1" | "on" | "true" => Some(true),
        _ => None,
    }
}

/// Statements the implicit transaction must not be opened in front of:
/// the ones that manage it themselves, and `SET`.
///
/// `SET` is on the list because MariaDB measurably does not start a
/// transaction for it — round 316's protocol probe read `0x0000` on the
/// reply to `SET autocommit=0`, i.e. AUTOCOMMIT cleared and NO
/// transaction bit. A statement that touches data starts it.
fn is_tx_control(sql: &str) -> bool {
    let verb = sql
        .trim_start()
        .split([' ', ';', '\t', '\n'])
        .next()
        .unwrap_or("");
    verb.eq_ignore_ascii_case("begin")
        || verb.eq_ignore_ascii_case("start")
        || verb.eq_ignore_ascii_case("commit")
        || verb.eq_ignore_ascii_case("rollback")
        || verb.eq_ignore_ascii_case("set")
}

fn handle_com_query(
    stream: &mut (dyn ReadWrite + '_),
    state: &Arc<ServerState>,
    sql: &str,
    start_seqno: u8,
    session_id: u32,
    conn_tx_id: spg_engine::TxId,
    conn_state: &Arc<crate::ConnState>,
    autocommit: &mut bool,
    caps: ClientCaps,
) -> std::io::Result<()> {
    let _scope = StatementScope::begin(conn_state, sql);
    // v7.39 (round 331, V50) — `SET autocommit=0|1`. The engine stores it
    // as a session GUC too (that is what `@@autocommit` reads); the wire
    // needs its own copy to drive the implicit transaction and the status
    // flags.
    if let Some(v) = parse_set_autocommit(sql) {
        *autocommit = v;
    }
    // Run the SQL through the engine. Mirrors pgwire's 'Q' (simple
    // query) path: dispatched into this connection's own transaction
    // slot so `BEGIN` / `COMMIT` / `ROLLBACK` bracket the connection's
    // statements and never collide with another connection (V22).
    // 7.38.1 S2.2 — the row-lock wait loop, mysql-wire edition.
    let mut waits = 0u32;
    // v8.0 — how long `pg_sleep` asked the host to sleep, taken under
    // the engine guard and served after it drops. The pgwire path has
    // done this since the sleep became real; this one had not, so the
    // same statement slept over one wire and returned at once over the
    // other.
    let mut pending_sleep_us;
    // 9.2.0 — first next to other connections' statements (a read
    // section) unless the statement ends a transaction or commits as it
    // ends; the engine sends back, before it does anything, one that
    // writes the committed database, and it runs again alone. With
    // autocommit off a transaction is opened before the statement runs.
    let in_tx = (!*autocommit && !is_tx_control(sql))
        || crate::handles::local(state).is_ok_and(|e| e.is_tx_open(conn_tx_id));
    let mut alone = crate::statement_starts_alone(sql, in_tx);
    let lock_deadline = mysql_lock_deadline(state);
    let (outcome, insert_id, logged) = loop {
        let attempt = {
            let Ok(mut engine) = (if alone {
                crate::handles::write(state)
            } else {
                crate::handles::read(state)
            }) else {
                return write_packet(
                    stream,
                    start_seqno,
                    &encode_err_packet(1815, "HY000", "engine lock poisoned"),
                );
            };
            // Re-install this connection's session on the shared engine: a
            // concurrent pgwire statement may have swapped current_session
            // to its own pid. Without this the mysql query would run under
            // another connection's dialect / params (V15).
            engine.set_current_session(session_id);
            open_implicit_transaction(&mut engine, conn_tx_id, *autocommit, sql, conn_state);
            // v7.40.11 — read the OK packet's insert id under the SAME
            // guard that ran the statement. It lives on the shared
            // engine, so a concurrent connection's insert between the
            // unlock and the reply would otherwise be reported as this
            // connection's generated key.
            // 9.2.0 (S2) — a write outside a transaction that only writes
            // rows a log reader can name is logged as them.
            if state.wal.is_some() {
                engine.request_row_redo();
            }
            let r = engine.execute_in(sql, conn_tx_id);
            if matches!(r, Err(spg_engine::EngineError::NeedsWriteSection)) {
                alone = true;
                continue;
            }
            let insert_id = engine.statement_insert_id();
            pending_sleep_us = engine.take_pending_sleep_us();
            // 9.2.0 — logged under the guard it ran under; see
            // `log_wire_statement`.
            let logged = if matches!(r, Err(spg_engine::EngineError::LockWouldBlock)) {
                Ok(crate::pgwire::Logged::default())
            } else {
                crate::pgwire::log_wire_statement(state, &mut engine, sql, &r, conn_state)
            };
            (r, insert_id, logged)
        };
        if matches!(attempt.0, Err(spg_engine::EngineError::LockWouldBlock)) {
            if std::time::Instant::now() >= lock_deadline {
                break (
                    Err(crate::failed_wait(
                        state,
                        conn_tx_id,
                        spg_engine::EngineError::Unsupported(
                            "canceling statement due to lock timeout".into(),
                        ),
                    )),
                    attempt.1,
                    attempt.2,
                );
            }
            crate::lock_wait_backoff(waits);
            waits += 1;
            continue;
        }
        break attempt;
    };
    if pending_sleep_us > 0 && outcome.is_ok() {
        let _ = crate::pgwire::serve_pg_sleep(pending_sleep_us, spg_engine::CancelToken::none());
    }
    let logged =
        roll_back_after_deadlock(state, session_id, conn_tx_id, conn_state, &outcome).and(logged);
    // v7.33 (A1) — persist the write (WAL/snapshot + audit) before
    // acking. The mysql-wire path was non-durable like pgwire pre-7.33:
    // a COM_QUERY write was lost on crash. A durability failure turns
    // the write into an error, never a silent OK.
    let outcome = crate::pgwire::settle(state, outcome, logged);
    // v7.39 (round 316, V37) — read the transaction state AFTER the
    // statement ran: a BEGIN reports IN_TRANS on its own reply, and a
    // COMMIT reports it cleared on its.
    let status = tx_status(state, conn_tx_id, *autocommit);
    conn_state.in_transaction.store(
        status & SERVER_STATUS_IN_TRANS != 0,
        std::sync::atomic::Ordering::Relaxed,
    );
    match outcome {
        Err(e) => {
            // v7.39.2 — the session's database has ONE home, and it is
            // the engine's `spg.database` GUC: `USE` writes there and
            // the wire's own `conn_state.database` copy is only written
            // by COM_INIT_DB, so reading that copy answered `spg` for a
            // connection that had said `USE testdb`.
            let db = {
                let eng = crate::handles::local(state).expect("engine");
                eng.session_param("spg.database")
                    .unwrap_or("spg")
                    .to_string()
            };
            let (errno, sqlstate, msg) = mysql_error_parts(&e, &db, sql);
            write_packet(
                stream,
                start_seqno,
                &encode_err_packet(errno, sqlstate, &msg),
            )?;
        }
        Ok(QueryResult::CommandOk { affected, .. }) => {
            write_packet(
                stream,
                start_seqno,
                &encode_ok_with_affected(
                    affected as u64,
                    insert_id,
                    tx_status(state, conn_tx_id, *autocommit),
                ),
            )?;
        }
        Ok(QueryResult::Rows { columns, rows }) => {
            encode_text_result_set(stream, &columns, &rows, start_seqno, status, caps)?;
        }
        // `QueryResult` is `#[non_exhaustive]` — future variants
        // surface as a structured error here until the wire shim
        // learns about them.
        Ok(_) => {
            write_packet(
                stream,
                start_seqno,
                &encode_err_packet(
                    1815,
                    "HY000",
                    "engine returned a QueryResult variant the MySQL-wire shim doesn't yet encode",
                ),
            )?;
        }
    }
    Ok(())
}

// ---- COM_STMT_PREPARE / EXECUTE ----------------------------

/// r1067 (7.38 S5.2) — MySQL prepared statements use bare `?`
/// placeholders; the engine's lexer reads a bare `?` as PG's jsonb
/// key-exists operator, so `WHERE id=?` failed COM_STMT_PREPARE with
/// a syntax error (sysbench's very first statement). Rewrite `?` to
/// `$1..$n` at the wire boundary — quote-, backtick-, and comment-
/// aware — so the engine sees its own placeholder spelling. Dialect
/// adaptation lives HERE, not in the shared parser.
fn rewrite_question_placeholders(sql: &str) -> String {
    let b = sql.as_bytes();
    let mut out = String::with_capacity(sql.len() + 8);
    let mut n = 0u16;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                let q = b[i];
                out.push(b[i] as char);
                i += 1;
                while i < b.len() {
                    out.push(b[i] as char);
                    if b[i] == q {
                        // '' style escape inside same-quote strings.
                        if i + 1 < b.len() && b[i + 1] == q {
                            out.push(b[i + 1] as char);
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'-' if i + 1 < b.len() && b[i + 1] == b'-' => {
                while i < b.len() && b[i] != b'\n' {
                    out.push(b[i] as char);
                    i += 1;
                }
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                out.push_str("/*");
                i += 2;
                while i < b.len() {
                    if b[i] == b'*' && i + 1 < b.len() && b[i + 1] == b'/' {
                        out.push_str("*/");
                        i += 2;
                        break;
                    }
                    out.push(b[i] as char);
                    i += 1;
                }
            }
            b'?' => {
                n += 1;
                out.push('$');
                out.push_str(&n.to_string());
                i += 1;
            }
            c => {
                out.push(c as char);
                i += 1;
            }
        }
    }
    out
}

fn handle_com_stmt_prepare(
    stream: &mut (dyn ReadWrite + '_),
    state: &Arc<ServerState>,
    prepared: &mut PreparedState,
    sql: &str,
    start_seqno: u8,
    session_id: u32,
    conn_tx_id: spg_engine::TxId,
    autocommit: bool,
    caps: ClientCaps,
) -> std::io::Result<()> {
    let status = tx_status(state, conn_tx_id, autocommit);
    // r1067 — `?` → `$N` before the engine ever sees the text.
    let sql_owned = rewrite_question_placeholders(sql);
    let sql = sql_owned.as_str();
    let (param_count, columns) = {
        // 9.2.0 — a PREPARE reads the catalog and writes nothing of it.
        let Ok(mut engine) = crate::handles::read(state) else {
            return write_packet(
                stream,
                start_seqno,
                &encode_err_packet(1815, "HY000", "engine lock poisoned"),
            );
        };
        // See handle_com_query — re-install this connection's session so
        // the statement lexes under its own MySQL dialect (V15).
        engine.set_current_session(session_id);
        match engine.prepare(sql) {
            Ok(stmt) => {
                let (param_oids, cols) = engine.describe_prepared(&stmt);
                (param_oids.len() as u16, cols)
            }
            Err(e) => {
                let msg = format!("{e:?}");
                return write_packet(stream, start_seqno, &encode_err_packet(1064, "42000", &msg));
            }
        }
    };
    let id = prepared.next_id.wrapping_add(1);
    prepared.next_id = id;
    let num_columns = columns.len() as u16;
    let entry = PreparedEntry {
        last_param_types: Vec::new(),
        sql: sql.to_string(),
        columns: columns.clone(),
        param_count,
    };
    prepared.by_id.insert(id, entry);

    // COM_STMT_PREPARE_OK: status(1) + stmt_id(4) + num_columns(2) +
    // num_params(2) + reserved(1) + warning_count(2)
    let mut payload = Vec::with_capacity(12);
    payload.push(0x00);
    payload.extend_from_slice(&id.to_le_bytes());
    payload.extend_from_slice(&num_columns.to_le_bytes());
    payload.extend_from_slice(&param_count.to_le_bytes());
    payload.push(0x00); // reserved
    payload.extend_from_slice(&0u16.to_le_bytes()); // warnings
    let mut seq = start_seqno;
    write_packet(stream, seq, &payload)?;
    seq = seq.wrapping_add(1);
    // ---- parameter definitions ----
    if param_count > 0 {
        for _ in 0..param_count {
            // SPG describe_prepared doesn't surface per-parameter
            // type info today — we hand back a generic
            // VAR_STRING column_def so the bind path remains
            // wire-correct. EXECUTE then dispatches on the
            // type byte the client sent.
            let placeholder = ColumnSchema {
                // v7.39.2 — a prepared-statement placeholder has no
                // declared spelling.
                mysql_declared_timestamp: false,
                mysql_float_md: None,
                declared_locally: false,
                collation_name: None,
                user_composite_type: None,
                acl: Vec::new(),
                name: "?".to_string(),
                ty: DataType::Text,
                nullable: true,
                auto_increment: false,
                default: None,
                runtime_default: None,
                user_enum_type: None,
                user_domain_type: None,
                on_update_runtime: None,
                collation: spg_storage::Collation::Binary,
                is_unsigned: false,
                inline_enum_variants: None,
                inline_set_variants: None,
                generated_stored_expr: None,
                identity: None,
                default_text: None,
                auto_restart: None,
                scalar_row_source: false,
                mysql_int_width: None,
                mysql_fsp: None,
            };
            let buf = encode_column_def_41(&placeholder);
            write_packet(stream, seq, &buf)?;
            seq = seq.wrapping_add(1);
        }
        // Marker closing the parameter definitions.
        write_packet(stream, seq, &encode_result_terminator(caps, status))?;
        seq = seq.wrapping_add(1);
    }
    // ---- result column definitions ----
    if num_columns > 0 {
        for c in &columns {
            let buf = encode_column_def_41(c);
            write_packet(stream, seq, &buf)?;
            seq = seq.wrapping_add(1);
        }
        // Marker closing the result column definitions.
        write_packet(stream, seq, &encode_result_terminator(caps, status))?;
    }
    Ok(())
}

fn handle_com_stmt_execute(
    stream: &mut (dyn ReadWrite + '_),
    state: &Arc<ServerState>,
    prepared: &mut PreparedState,
    payload: &[u8],
    start_seqno: u8,
    session_id: u32,
    conn_tx_id: spg_engine::TxId,
    conn_state: &Arc<crate::ConnState>,
    autocommit: bool,
    caps: ClientCaps,
) -> std::io::Result<()> {
    if payload.len() < 9 {
        return write_packet(
            stream,
            start_seqno,
            &encode_err_packet(1064, "42000", "COM_STMT_EXECUTE payload truncated"),
        );
    }
    let stmt_id = u32::from_le_bytes(payload[..4].try_into().unwrap());
    let _flags = payload[4];
    let _iteration = u32::from_le_bytes(payload[5..9].try_into().unwrap());

    let mut entry = match prepared.by_id.get(&stmt_id) {
        Some(e) => e.clone_for_exec(),
        None => {
            return write_packet(
                stream,
                start_seqno,
                &encode_err_packet(
                    1243,
                    "HY000",
                    &format!("Unknown prepared statement handler ({stmt_id})"),
                ),
            );
        }
    };

    let _scope = StatementScope::begin(conn_state, &entry.sql);
    // 9.1.0 — kept for the stats record below, before the binary
    // parameters are parsed into `entry`.
    let entry_sql = entry.sql.clone();

    // Parse parameters per the binary protocol.
    let parse_res = parse_execute_params(&mut entry, &payload[9..]);
    // r1067 — persist the cached types into the ROSTER entry (the
    // local `entry` is a per-execute clone): the next EXECUTE with
    // flag 0 must find them.
    if let Some(orig) = prepared.by_id.get_mut(&stmt_id) {
        orig.last_param_types = entry.last_param_types.clone();
    }
    let params = match parse_res {
        Ok(p) => p,
        Err(msg) => {
            return write_packet(stream, start_seqno, &encode_err_packet(1064, "42000", &msg));
        }
    };

    // Bind + execute via engine.
    // 7.38.1 S2.2 — row-lock wait loop (see handle_com_query).
    let mut waits = 0u32;
    // 9.2.0 — read section first; see handle_com_query.
    let in_tx = (!autocommit && !is_tx_control(&entry.sql))
        || crate::handles::local(state).is_ok_and(|e| e.is_tx_open(conn_tx_id));
    let mut alone = crate::statement_starts_alone(&entry.sql, in_tx);
    let lock_deadline = mysql_lock_deadline(state);
    let (outcome, insert_id, logged) = loop {
        let attempt = {
            let Ok(mut engine) = (if alone {
                crate::handles::write(state)
            } else {
                crate::handles::read(state)
            }) else {
                return write_packet(
                    stream,
                    start_seqno,
                    &encode_err_packet(1815, "HY000", "engine lock poisoned"),
                );
            };
            // See handle_com_query — re-install this connection's session (V15).
            engine.set_current_session(session_id);
            // 9.2.0 — and open the implicit transaction as it does: with
            // autocommit off a prepared write committed on the spot, and a
            // ROLLBACK did not undo it.
            open_implicit_transaction(&mut engine, conn_tx_id, autocommit, &entry.sql, conn_state);
            let stmt = match engine.prepare(&entry.sql) {
                Ok(s) => s,
                Err(e) => {
                    let msg = format!("{e:?}");
                    return write_packet(
                        stream,
                        start_seqno,
                        &encode_err_packet(1064, "42000", &msg),
                    );
                }
            };
            // v7.33 (A1) — render the bind-final SQL for the WAL before
            // execute_prepared consumes the statement (writes only; a
            // substitute failure leaves render None and execute reports it).
            let is_select = matches!(&stmt, spg_sql::ast::Statement::Select(_));
            let render = if is_select {
                None
            } else {
                let mut bind = stmt.clone();
                spg_engine::substitute_placeholders(&mut bind, &params)
                    .ok()
                    .map(|()| bind.to_string())
            };
            // See the COM_QUERY path: the insert id is read under the
            // guard that ran the statement.
            // 9.1.0 — with the PREPARE's own text, so the statement
            // reaches `spg_stat_query` and the slow-query log the way a
            // simple-query one does.
            if state.wal.is_some() {
                engine.request_row_redo();
            }
            let r = engine.execute_prepared_in_as(
                stmt,
                &params,
                conn_tx_id,
                spg_engine::CancelToken::none(),
                Some(entry_sql.as_str()),
            );
            if matches!(r, Err(spg_engine::EngineError::NeedsWriteSection)) {
                alone = true;
                continue;
            }
            let insert_id = engine.statement_insert_id();
            // 9.2.0 — logged under the guard it ran under; see
            // `log_wire_statement`. A write whose bind-final text could not
            // be rendered used to run and go unlogged; it is an error now.
            let logged = match &render {
                _ if matches!(r, Err(spg_engine::EngineError::LockWouldBlock)) => {
                    Ok(crate::pgwire::Logged::default())
                }
                Some(text) => {
                    crate::pgwire::log_wire_statement(state, &mut engine, text, &r, conn_state)
                }
                None if is_select => crate::pgwire::log_wire_statement(
                    state,
                    &mut engine,
                    &entry_sql,
                    &r,
                    conn_state,
                ),
                None => Err(std::io::Error::other(
                    "the statement could not be rendered for the write-ahead log",
                )),
            };
            (r, insert_id, logged)
        };
        if matches!(attempt.0, Err(spg_engine::EngineError::LockWouldBlock)) {
            if std::time::Instant::now() >= lock_deadline {
                break (
                    Err(crate::failed_wait(
                        state,
                        conn_tx_id,
                        spg_engine::EngineError::Unsupported(
                            "canceling statement due to lock timeout".into(),
                        ),
                    )),
                    attempt.1,
                    attempt.2,
                );
            }
            crate::lock_wait_backoff(waits);
            waits += 1;
            continue;
        }
        break attempt;
    };
    let logged =
        roll_back_after_deadlock(state, session_id, conn_tx_id, conn_state, &outcome).and(logged);
    let status = tx_status(state, conn_tx_id, autocommit);
    conn_state.in_transaction.store(
        status & SERVER_STATUS_IN_TRANS != 0,
        std::sync::atomic::Ordering::Relaxed,
    );
    // v7.33 (A1) — the prepared write is durable before it is acked
    // (it was non-durable pre-7.33, lost on crash).
    let outcome = crate::pgwire::settle(state, outcome, logged);
    match outcome {
        Err(e) => {
            // v7.39.2 — the session's database has ONE home, and it is
            // the engine's `spg.database` GUC: `USE` writes there and
            // the wire's own `conn_state.database` copy is only written
            // by COM_INIT_DB, so reading that copy answered `spg` for a
            // connection that had said `USE testdb`.
            let db = {
                let eng = crate::handles::local(state).expect("engine");
                eng.session_param("spg.database")
                    .unwrap_or("spg")
                    .to_string()
            };
            let (errno, sqlstate, msg) = mysql_error_parts(&e, &db, &entry.sql);
            write_packet(
                stream,
                start_seqno,
                &encode_err_packet(errno, sqlstate, &msg),
            )?;
        }
        Ok(QueryResult::CommandOk { affected, .. }) => {
            write_packet(
                stream,
                start_seqno,
                &encode_ok_with_affected(
                    affected as u64,
                    insert_id,
                    tx_status(state, conn_tx_id, autocommit),
                ),
            )?;
        }
        Ok(QueryResult::Rows { columns, rows }) => {
            // v7.17.0 Phase 3.P0-76 — true binary result rows.
            encode_binary_result_set(stream, &columns, &rows, start_seqno, status, caps)?;
        }
        Ok(_) => {
            write_packet(
                stream,
                start_seqno,
                &encode_err_packet(
                    1815,
                    "HY000",
                    "engine returned a QueryResult variant the binary EXECUTE path doesn't yet encode",
                ),
            )?;
        }
    }
    Ok(())
}

// ---- binary result set (P0-76) ------------------------------

fn encode_binary_result_set(
    stream: &mut (dyn ReadWrite + '_),
    columns: &[ColumnSchema],
    rows: &[spg_storage::Row],
    start_seqno: u8,
    status: u16,
    caps: ClientCaps,
) -> std::io::Result<()> {
    // 1) column_count packet.
    let mut payload = Vec::new();
    encode_lenenc_int(&mut payload, columns.len() as u64);
    let mut seq = start_seqno;
    write_packet(stream, seq, &payload)?;
    seq = seq.wrapping_add(1);
    // 2) column_def_41 packets (same shape as text protocol).
    for c in columns {
        let buf = encode_column_def_41(c);
        write_packet(stream, seq, &buf)?;
        seq = seq.wrapping_add(1);
    }
    // 3) the marker closing the column definitions — see the text path.
    if !caps.deprecate_eof() {
        write_packet(stream, seq, &encode_eof_packet(status))?;
        seq = seq.wrapping_add(1);
    }
    // 4) binary row packets.
    for row in rows {
        let buf = encode_binary_row(&row.values, columns);
        write_packet(stream, seq, &buf)?;
        seq = seq.wrapping_add(1);
    }
    // 5) trailing marker — carries the transaction bit, as MariaDB's does.
    write_packet(stream, seq, &encode_result_terminator(caps, status))?;
    Ok(())
}

fn encode_binary_row(values: &[Value], columns: &[ColumnSchema]) -> Vec<u8> {
    let n = values.len();
    let bitmap_len = (n + 7 + 2) / 8;
    let mut out = Vec::with_capacity(1 + bitmap_len + values.len() * 8);
    out.push(0x00); // packet header
    // Reserve space for the NULL bitmap; we'll fill in shortly.
    let bitmap_start = out.len();
    out.extend(std::iter::repeat_n(0u8, bitmap_len));
    for (i, v) in values.iter().enumerate() {
        if matches!(v, Value::Null) {
            let bit_idx = i + 2; // first 2 bits reserved
            out[bitmap_start + bit_idx / 8] |= 1 << (bit_idx % 8);
            continue;
        }
        let ty = columns.get(i).map(|c| c.ty);
        encode_binary_value(&mut out, v, ty);
    }
    out
}

fn encode_binary_value(out: &mut Vec<u8>, v: &Value, declared: Option<DataType>) {
    match v {
        Value::Null => {} // handled by NULL bitmap caller-side
        Value::Bool(b) => out.push(u8::from(*b)),
        Value::SmallInt(n) => out.extend_from_slice(&n.to_le_bytes()),
        Value::Int(n) => out.extend_from_slice(&n.to_le_bytes()),
        Value::BigInt(n) => out.extend_from_slice(&n.to_le_bytes()),
        Value::Float(f) => out.extend_from_slice(&f.to_le_bytes()),
        // v7.39 — REAL is a MySQL FLOAT (4-byte little-endian).
        Value::Real(x) => out.extend_from_slice(&x.to_le_bytes()),
        Value::Text(s) | Value::Json(s) => {
            encode_lenenc_string(out, s.as_bytes());
        }
        // v7.39 (bpchar epic) — MySQL strips CHAR(n) trailing pad on
        // retrieval (opposite of PG's padded display).
        Value::BpChar(s) => {
            encode_lenenc_string(out, s.trim_end_matches(' ').as_bytes());
        }
        Value::Date(days) => encode_binary_date(out, *days),
        Value::Timestamp(us) => {
            let is_tz = matches!(declared, Some(DataType::Timestamptz));
            encode_binary_datetime(out, *us, is_tz);
        }
        Value::Bytes(b) => encode_lenenc_string(out, b),
        // Everything else (Numeric, Vector, TsVector, Range,
        // Hstore, Money, UUID, Interval, Inet, MacAddr, etc.)
        // serialises as the engine's canonical text — same
        // shape clients see through the text-protocol path.
        other => {
            let text = value_to_mysql_text(other);
            encode_lenenc_string(out, text.as_bytes());
        }
    }
}

fn encode_binary_date(out: &mut Vec<u8>, days_since_epoch: i32) {
    // 1 byte length + (4 bytes: year u16, month u8, day u8)
    let (year, month, day) = ymd_from_days_since_epoch(days_since_epoch);
    out.push(4);
    out.extend_from_slice(&year.to_le_bytes());
    out.push(month);
    out.push(day);
}

fn encode_binary_datetime(out: &mut Vec<u8>, micros_since_epoch: i64, _is_tz: bool) {
    let days = micros_since_epoch.div_euclid(86_400_000_000) as i32;
    let intra_day_us = micros_since_epoch.rem_euclid(86_400_000_000) as u64;
    let (year, month, day) = ymd_from_days_since_epoch(days);
    let hour = (intra_day_us / 3_600_000_000) as u8;
    let rem = intra_day_us % 3_600_000_000;
    let minute = (rem / 60_000_000) as u8;
    let rem = rem % 60_000_000;
    let second = (rem / 1_000_000) as u8;
    let us = rem % 1_000_000;
    if us == 0 && hour == 0 && minute == 0 && second == 0 {
        // Date-only DATETIME — 4-byte form.
        out.push(4);
        out.extend_from_slice(&year.to_le_bytes());
        out.push(month);
        out.push(day);
        return;
    }
    if us == 0 {
        out.push(7);
        out.extend_from_slice(&year.to_le_bytes());
        out.push(month);
        out.push(day);
        out.push(hour);
        out.push(minute);
        out.push(second);
        return;
    }
    out.push(11);
    out.extend_from_slice(&year.to_le_bytes());
    out.push(month);
    out.push(day);
    out.push(hour);
    out.push(minute);
    out.push(second);
    out.extend_from_slice(&(us as u32).to_le_bytes());
}

/// Civil-calendar split — same algorithm SPG's engine uses for
/// DATE rendering. Returns (year, month, day) where year fits
/// u16 (1970-2155 covers the practical range; year < 0 is
/// rendered as 0 to keep the field width sane).
fn ymd_from_days_since_epoch(days: i32) -> (u16, u8, u8) {
    // Re-use the engine's canonical formatter then re-parse —
    // gives one source of truth for the Y/M/D split logic.
    let text = spg_engine::eval::format_date(days);
    let bytes = text.as_bytes();
    let year: u16 = std::str::from_utf8(&bytes[..4])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let month: u8 = std::str::from_utf8(&bytes[5..7])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let day: u8 = std::str::from_utf8(&bytes[8..10])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    (year, month, day)
}

impl PreparedEntry {
    fn clone_for_exec(&self) -> Self {
        Self {
            last_param_types: self.last_param_types.clone(),
            sql: self.sql.clone(),
            columns: self.columns.clone(),
            param_count: self.param_count,
        }
    }
}

/// Parse the bind-time payload of COM_STMT_EXECUTE.
///
/// Layout (after the 9-byte header the caller consumed):
///   * `(num_params + 7) / 8` bytes — NULL bitmap
///   * 1 byte `new_params_bound_flag`
///     * == 1: `2 * num_params` bytes (1 byte type, 1 byte
///       signed) + per-value encoded data
///     * == 0: reuse last bound types (we don't cache, so this
///       surfaces as an error)
fn parse_execute_params(
    entry: &mut PreparedEntry,
    payload: &[u8],
) -> Result<Vec<Value<'static>>, String> {
    let n = entry.param_count as usize;
    if n == 0 {
        return Ok(Vec::new());
    }
    let null_bitmap_len = (n + 7) / 8;
    if payload.len() < null_bitmap_len + 1 {
        return Err("EXECUTE payload truncated (null bitmap)".to_string());
    }
    let null_bitmap = &payload[..null_bitmap_len];
    let mut pos = null_bitmap_len;
    let new_params_bound = payload[pos];
    pos += 1;
    // r1067 — flag 0 means "same types as last time": MySQL clients
    // send the type block once per statement lifetime. sysbench's
    // whole run EXECUTEs with flag 0 after the first iteration, and
    // this used to be a hard error.
    let types: Vec<(u8, u8)> = if new_params_bound == 1 {
        if payload.len() < pos + 2 * n {
            return Err("EXECUTE payload truncated (param types)".to_string());
        }
        let t: Vec<(u8, u8)> = (0..n)
            .map(|i| (payload[pos + 2 * i], payload[pos + 2 * i + 1]))
            .collect();
        entry.last_param_types = t.clone();
        pos += 2 * n;
        t
    } else {
        if entry.last_param_types.len() != n {
            return Err(
                "EXECUTE with new_params_bound_flag = 0 but no cached types for this statement"
                    .to_string(),
            );
        }
        entry.last_param_types.clone()
    };
    let mut values_pos = pos;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let is_null = (null_bitmap[i / 8] >> (i % 8)) & 1 == 1;
        if is_null {
            out.push(Value::Null);
            continue;
        }
        let ty_byte = types[i].0;
        let unsigned_flag = types[i].1 & 0x80 != 0;
        let (value, consumed) = decode_binary_param(ty_byte, unsigned_flag, &payload[values_pos..])
            .map_err(|e| format!("param {i}: {e}"))?;
        out.push(value);
        values_pos += consumed;
        let _ = pos;
    }
    Ok(out)
}

fn decode_binary_param(
    ty: u8,
    unsigned: bool,
    buf: &[u8],
) -> Result<(Value<'static>, usize), String> {
    match ty {
        // MYSQL_TYPE_TINY
        0x01 => {
            if buf.is_empty() {
                return Err("truncated TINY".to_string());
            }
            let v = if unsigned {
                i16::from(buf[0])
            } else {
                i16::from(buf[0] as i8)
            };
            Ok((Value::SmallInt(v), 1))
        }
        // MYSQL_TYPE_SHORT / YEAR
        0x02 | 0x0d => {
            if buf.len() < 2 {
                return Err("truncated SHORT".to_string());
            }
            let v = if unsigned {
                i32::from(u16::from_le_bytes([buf[0], buf[1]]))
            } else {
                i32::from(i16::from_le_bytes([buf[0], buf[1]]))
            };
            Ok((Value::Int(v), 2))
        }
        // MYSQL_TYPE_LONG / INT24
        0x03 | 0x09 => {
            if buf.len() < 4 {
                return Err("truncated LONG".to_string());
            }
            let v = if unsigned {
                i64::from(u32::from_le_bytes(buf[..4].try_into().unwrap()))
            } else {
                i64::from(i32::from_le_bytes(buf[..4].try_into().unwrap()))
            };
            if let Ok(small) = i32::try_from(v) {
                Ok((Value::Int(small), 4))
            } else {
                Ok((Value::BigInt(v), 4))
            }
        }
        // MYSQL_TYPE_LONGLONG
        0x08 => {
            if buf.len() < 8 {
                return Err("truncated LONGLONG".to_string());
            }
            let v = if unsigned {
                i64::try_from(u64::from_le_bytes(buf[..8].try_into().unwrap()))
                    .map_err(|e| e.to_string())?
            } else {
                i64::from_le_bytes(buf[..8].try_into().unwrap())
            };
            Ok((Value::BigInt(v), 8))
        }
        // MYSQL_TYPE_FLOAT
        0x04 => {
            if buf.len() < 4 {
                return Err("truncated FLOAT".to_string());
            }
            let v = f32::from_le_bytes(buf[..4].try_into().unwrap());
            Ok((Value::Float(f64::from(v)), 4))
        }
        // MYSQL_TYPE_DOUBLE
        0x05 => {
            if buf.len() < 8 {
                return Err("truncated DOUBLE".to_string());
            }
            let v = f64::from_le_bytes(buf[..8].try_into().unwrap());
            Ok((Value::Float(v), 8))
        }
        // MYSQL_TYPE_NULL
        0x06 => Ok((Value::Null, 0)),
        // String-shaped: VAR_STRING / STRING / VARCHAR / BLOB /
        // TINY_BLOB / MEDIUM_BLOB / LONG_BLOB / TEXT / GEOMETRY /
        // DECIMAL / NEWDECIMAL / JSON / BIT
        0xfd | 0xfe | 0x0f | 0xfc | 0xfb | 0xfa | 0xf9 | 0xf8 | 0xf5 | 0xf6 | 0x00 | 0x10 => {
            let mut cursor = Cursor::new(buf);
            let n = cursor
                .lenenc_int()
                .ok_or_else(|| "truncated string lenenc".to_string())?;
            let bytes = cursor
                .bytes(n as usize)
                .ok_or_else(|| "truncated string body".to_string())?;
            let consumed = (n as usize)
                + match buf.first() {
                    Some(b) if *b < 0xfb => 1,
                    Some(0xfc) => 3,
                    Some(0xfd) => 4,
                    Some(0xfe) => 9,
                    _ => 1,
                };
            let s = String::from_utf8_lossy(&bytes).into_owned();
            Ok((Value::text(s), consumed))
        }
        other => Err(format!("unsupported binary param type 0x{other:02x}")),
    }
}

// ---- COM_FIELD_LIST -----------------------------------------

/// v7.17.0 Phase 3.P0-75 — `mysqldump --opt` uses this to
/// probe a table's column shape ahead of `SELECT * FROM <table>`.
/// Payload shape (post-cmd byte): `<table_name>\0[<wildcard>]`.
/// We ignore the wildcard (every column gets a column_def_41
/// regardless) and return either:
///   * N column_def_41 packets + EOF / OK on success
///   * ERR(1146) when the table is missing.
fn handle_com_field_list(
    stream: &mut (dyn ReadWrite + '_),
    state: &Arc<ServerState>,
    payload: &[u8],
    start_seqno: u8,
    caps: ClientCaps,
) -> std::io::Result<()> {
    let nul = payload
        .iter()
        .position(|b| *b == 0)
        .unwrap_or(payload.len());
    let table = std::str::from_utf8(&payload[..nul]).unwrap_or("");
    let cols_opt = {
        let Ok(engine) = crate::handles::read(state) else {
            return write_packet(
                stream,
                start_seqno,
                &encode_err_packet(1815, "HY000", "engine lock poisoned"),
            );
        };
        engine
            .catalog()
            .get(table)
            .map(|t| t.schema().columns.clone())
    };
    let cols = match cols_opt {
        Some(c) => c,
        None => {
            return write_packet(
                stream,
                start_seqno,
                &encode_err_packet(1146, "42S02", &format!("Table '{table}' doesn't exist")),
            );
        }
    };
    let mut seq = start_seqno;
    for c in &cols {
        let buf = encode_column_def_41(c);
        write_packet(stream, seq, &buf)?;
        seq = seq.wrapping_add(1);
    }
    // Trailing marker. COM_FIELD_LIST is a schema probe with no statement
    // behind it; it reports the plain status, as the handshake does.
    write_packet(
        stream,
        seq,
        &encode_result_terminator(caps, SERVER_STATUS_AUTOCOMMIT),
    )?;
    Ok(())
}

// ---- text-protocol result set -------------------------------

fn encode_text_result_set(
    stream: &mut (dyn ReadWrite + '_),
    columns: &[ColumnSchema],
    rows: &[spg_storage::Row],
    start_seqno: u8,
    status: u16,
    caps: ClientCaps,
) -> std::io::Result<()> {
    // 1) column_count packet — single length-encoded integer.
    let mut payload = Vec::new();
    encode_lenenc_int(&mut payload, columns.len() as u64);
    let mut seq = start_seqno;
    write_packet(stream, seq, &payload)?;
    seq = seq.wrapping_add(1);
    // 2) column_def_41 packets — one per column.
    for c in columns {
        let buf = encode_column_def_41(c);
        write_packet(stream, seq, &buf)?;
        seq = seq.wrapping_add(1);
    }
    // 3) the marker that closes the column definitions. Only a client
    // that took CLIENT_DEPRECATE_EOF may have it left out; one that did
    // not is still counting on it to know the rows have started.
    if !caps.deprecate_eof() {
        write_packet(stream, seq, &encode_eof_packet(status))?;
        seq = seq.wrapping_add(1);
    }
    // 4) row packets.
    for row in rows {
        let buf = encode_text_row(&row.values, columns);
        write_packet(stream, seq, &buf)?;
        seq = seq.wrapping_add(1);
    }
    // 5) the trailing marker. The flags report the transaction state, as
    // MariaDB's terminator does.
    write_packet(stream, seq, &encode_result_terminator(caps, status))?;
    Ok(())
}

fn encode_column_def_41(c: &ColumnSchema) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    // catalog — always "def" per MySQL spec.
    encode_lenenc_string(&mut buf, b"def");
    // schema (empty for v7.17 — no SHOW SCHEMAS dispatch here)
    encode_lenenc_string(&mut buf, b"");
    // table / org_table (empty for now — engine doesn't surface
    // the source table for projection items)
    encode_lenenc_string(&mut buf, b"");
    encode_lenenc_string(&mut buf, b"");
    // name / org_name — the projected column label.
    encode_lenenc_string(&mut buf, c.name.as_bytes());
    encode_lenenc_string(&mut buf, c.name.as_bytes());
    // 1-byte fixed-length field length marker.
    buf.push(0x0c);
    // character set. utf8mb4 = 0x002d (45) — matches what we
    // advertise in the greeting (the 0xff byte in HandshakeV10
    // is the same collation in a different namespace).
    buf.extend_from_slice(&0x002d_u16.to_le_bytes());
    // column length — set per-type, padded large enough for the
    // text representation of any value the engine could produce.
    let column_length = column_length_for(c.ty);
    buf.extend_from_slice(&column_length.to_le_bytes());
    // column type byte
    buf.push(mysql_field_type(c.ty));
    // flags: NOT NULL = 0x0001; mostly leave 0 elsewhere.
    let flags: u16 = u16::from(!c.nullable);
    buf.extend_from_slice(&flags.to_le_bytes());
    // decimals: 0x1f = "no fixed decimal point" for floats.
    let decimals: u8 = match c.ty {
        DataType::Float => 0x1f,
        // v7.39 (round 271) — the protocol's decimals byte is a u8;
        // a scale past it saturates rather than truncating to a wrong
        // small number.
        DataType::Numeric { scale, .. } => u8::try_from(scale).unwrap_or(0x1f),
        _ => 0x00,
    };
    buf.push(decimals);
    // 2-byte trailing filler.
    buf.extend_from_slice(&[0u8, 0u8]);
    buf
}

fn encode_text_row(values: &[Value], columns: &[ColumnSchema]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(values.len() * 8);
    for (i, v) in values.iter().enumerate() {
        match v {
            Value::Null => {
                // MySQL text protocol: NULL is a single byte 0xfb.
                buf.push(0xfb);
            }
            // v7.39.2 — a binary string goes out as its bytes. MySQL's
            // `X'41'` is the byte 0x41 and prints as `A`; routing it
            // through the text renderer gave PG's `\x41` form, and
            // rendering it through a String would re-encode any byte
            // above 0x7f as two UTF-8 bytes.
            Value::Bytes(b) => encode_lenenc_string(&mut buf, b),
            other => {
                // v7.39 (round 425) — a temporal column with a DECLARED
                // fractional-seconds precision prints exactly that many
                // digits, zero-padded (`DATETIME(3)` -> `.250`, `.000`).
                // `None` (every PG column, and any expression that reads no
                // MySQL temporal column) keeps the engine's own rendering.
                let text = match columns.get(i).and_then(|c| c.mysql_fsp) {
                    Some(fsp) => spg_engine::eval::value_to_text_with_fsp(other, Some(fsp)),
                    None => value_to_mysql_text(other),
                };
                encode_lenenc_string(&mut buf, text.as_bytes());
            }
        }
    }
    buf
}

fn value_to_mysql_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(), // handled by caller
        Value::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        Value::SmallInt(n) => n.to_string(),
        Value::Int(n) => n.to_string(),
        Value::BigInt(n) => n.to_string(),
        // v7.39.2 — the wire had its OWN float rendering here: Rust's
        // Display for f64 and PostgreSQL's `float4out` for f32, so
        // neither followed MySQL's rule however the engine was
        // configured. The engine's MySQL renderers are the one
        // implementation — measured on 9.7.2, a FLOAT prints to six
        // significant digits and both widths stay in fixed notation for
        // decimal exponents in [-15, 14].
        Value::Float(f) => spg_engine::eval::format_float_mysql(*f),
        Value::Real(x) => spg_engine::eval::format_real_mysql(*x),
        Value::Text(s) | Value::Json(s) => s.to_string(),
        // v7.39 (bpchar epic) — MySQL strips CHAR(n) trailing pad on retrieval.
        Value::BpChar(s) => s.trim_end_matches(' ').to_string(),
        Value::Date(days) => format_date_mysql(*days),
        Value::Timestamp(us) => format_timestamp_mysql(*us),
        // v7.39 — every remaining variant renders the engine's
        // canonical text (the Debug fallback leaked struct shapes).
        other => spg_engine::eval::value_to_text(other),
    }
}

fn format_date_mysql(days_since_epoch: i32) -> String {
    // `YYYY-MM-DD` per MySQL DATE text format — same shape as
    // SPG engine's canonical PG-style DATE render.
    spg_engine::eval::format_date(days_since_epoch)
}

fn format_timestamp_mysql(us: i64) -> String {
    // `YYYY-MM-DD HH:MM:SS[.ffffff]` per MySQL DATETIME text
    // format. SPG's format_timestamp produces the PG-canonical
    // `YYYY-MM-DD HH:MM:SS` form already.
    spg_engine::eval::format_timestamp(us)
}

fn mysql_field_type(ty: DataType) -> u8 {
    match ty {
        DataType::Bool => 0x01,     // MYSQL_TYPE_TINY
        DataType::SmallInt => 0x02, // MYSQL_TYPE_SHORT
        DataType::Int => 0x03,      // MYSQL_TYPE_LONG
        DataType::BigInt => 0x08,   // MYSQL_TYPE_LONGLONG
        DataType::Float => 0x05,    // MYSQL_TYPE_DOUBLE
        // v7.39.2 — a 4-byte float. `Real` was absent from this map and
        // fell to the VAR_STRING catch-all below, while
        // `encode_binary_value` wrote four raw little-endian bytes for
        // it: a prepared-statement client was told "string" and handed
        // a float's bytes, and read them as text. Nothing declared a
        // Real column on the MySQL wire until FLOAT stopped widening to
        // 8 bytes, which is what brought it into view.
        DataType::Real => 0x04,      // MYSQL_TYPE_FLOAT
        DataType::Date => 0x0a,      // MYSQL_TYPE_DATE
        DataType::Timestamp => 0x07, // MYSQL_TYPE_TIMESTAMP
        DataType::Timestamptz => 0x07,
        DataType::Json | DataType::Jsonb => 0xf5, // MYSQL_TYPE_JSON
        DataType::Numeric { .. } => 0xf6,         // MYSQL_TYPE_NEWDECIMAL
        DataType::Bytes => 0xfc,                  // MYSQL_TYPE_BLOB
        // Everything else (Text, Char, Varchar, Uuid, vectors,
        // arrays, ts*, range, hstore, money, time*) decodes as a
        // varchar-string on the wire — clients see the engine's
        // canonical text rendering.
        _ => 0xfd, // MYSQL_TYPE_VAR_STRING
    }
}

fn column_length_for(ty: DataType) -> u32 {
    match ty {
        DataType::Bool => 1,
        DataType::SmallInt => 6,
        DataType::Int => 11,
        DataType::BigInt => 20,
        DataType::Float => 22,
        DataType::Real => 12,
        DataType::Date => 10,
        DataType::Timestamp | DataType::Timestamptz => 26,
        DataType::Numeric { precision, .. } => u32::from(precision) + 2,
        // Large pad for text-shaped — most clients only use this
        // as an upper bound for column display width.
        _ => 16_777_215,
    }
}

// ---- OK / lenenc helpers ------------------------------------

/// v7.40.11 — the third field is the key the statement just made, and
/// it was the literal 0 for every statement this server has ever
/// answered. JDBC reads it back as `getGeneratedKeys()`, so every
/// `RETURN_GENERATED_KEYS` insert through Connector/J failed with
/// `Illegal operation on empty result set` — measured — while the row
/// itself was written and `SELECT LAST_INSERT_ID()` answered correctly.
/// The two are different quantities; see `Engine::statement_insert_id`.
pub(crate) fn encode_ok_with_affected(affected: u64, insert_id: u64, status: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(11);
    out.push(0x00);
    encode_lenenc_int(&mut out, affected);
    encode_lenenc_int(&mut out, insert_id);
    out.extend_from_slice(&status.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // warnings
    out
}

pub(crate) fn encode_lenenc_int(buf: &mut Vec<u8>, v: u64) {
    if v < 251 {
        buf.push(v as u8);
    } else if v < 1 << 16 {
        buf.push(0xfc);
        buf.extend_from_slice(&(v as u16).to_le_bytes());
    } else if v < 1 << 24 {
        buf.push(0xfd);
        let bytes = (v as u32).to_le_bytes();
        buf.extend_from_slice(&bytes[..3]);
    } else {
        buf.push(0xfe);
        buf.extend_from_slice(&v.to_le_bytes());
    }
}

pub(crate) fn encode_lenenc_string(buf: &mut Vec<u8>, bytes: &[u8]) {
    encode_lenenc_int(buf, bytes.len() as u64);
    buf.extend_from_slice(bytes);
}

/// Outcome of verifying a HandshakeResponse41 against the engine's
/// user store.
#[derive(Debug)]
enum AuthOutcome {
    Ok,
    /// v7.17.0 Phase 3.P0-72 — caching_sha2_password fast-path
    /// success. Different from `Ok` because the protocol
    /// requires an Auth More Data (0x01 0x03) packet ahead of
    /// the OK so the client knows the cache hit happened
    /// without an RSA exchange.
    CachingSha2FastAuthOk,
    AccessDenied(String),
    PluginMismatch(String),
}

fn verify_handshake_response(
    state: &Arc<ServerState>,
    response: &HandshakeResponse41,
    scramble: &[u8],
) -> AuthOutcome {
    let plugin = response
        .auth_plugin_name
        .as_deref()
        .unwrap_or(AUTH_PLUGIN_NATIVE);
    let engine = match crate::handles::read(state) {
        Ok(e) => e,
        Err(_) => {
            return AuthOutcome::AccessDenied(
                "engine lock poisoned; refusing connection".to_string(),
            );
        }
    };
    // Open mode — no users registered → accept any plugin.
    if engine.users().is_empty() {
        return match plugin {
            AUTH_PLUGIN_NATIVE => AuthOutcome::Ok,
            AUTH_PLUGIN_CACHING_SHA2 => AuthOutcome::CachingSha2FastAuthOk,
            other => AuthOutcome::PluginMismatch(other.to_string()),
        };
    }
    let user = &response.username;
    let Some(record) = engine.users().get(user) else {
        return AuthOutcome::AccessDenied(format!("Access denied for user '{user}'"));
    };
    if response.auth_response.is_empty() {
        return AuthOutcome::AccessDenied(format!(
            "Access denied for user '{user}' (empty password)"
        ));
    }
    match plugin {
        AUTH_PLUGIN_NATIVE => {
            if record.verify_mysql_native_password(scramble, &response.auth_response) {
                AuthOutcome::Ok
            } else {
                AuthOutcome::AccessDenied(format!(
                    "Access denied for user '{user}' (using mysql_native_password)"
                ))
            }
        }
        AUTH_PLUGIN_CACHING_SHA2 => {
            if record.verify_caching_sha2_password(scramble, &response.auth_response) {
                AuthOutcome::CachingSha2FastAuthOk
            } else {
                // RSA full-auth fallback is a v7.18 carve-out —
                // surface as Access Denied with a hint.
                AuthOutcome::AccessDenied(format!(
                    "Access denied for user '{user}' (caching_sha2_password fast path failed; RSA full-auth fallback not yet implemented)"
                ))
            }
        }
        other => AuthOutcome::PluginMismatch(other.to_string()),
    }
}

/// Minimal OK packet — protocol-41 shape.
///   0x00 header + lenenc affected_rows(=0) + lenenc last_insert_id(=0)
///   + 2-byte status_flags(AUTOCOMMIT) + 2-byte warnings(=0)
pub(crate) fn encode_ok_packet(status: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(7);
    out.push(0x00);
    out.push(0); // affected_rows = 0
    out.push(0); // last_insert_id = 0
    out.extend_from_slice(&status.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // warnings
    out
}

/// v7.39 (round 504) — EOF packet, protocol-41 shape.
///   0xfe header + 2-byte warnings(=0) + 2-byte status_flags
///
/// Measured off MariaDB 11 answering `SELECT 1` to a client that did not
/// take CLIENT_DEPRECATE_EOF: `fe 00 00 02 00`, once to close the column
/// definitions and once to close the rows.
pub(crate) fn encode_eof_packet(status: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.push(0xfe);
    out.extend_from_slice(&0u16.to_le_bytes()); // warnings
    out.extend_from_slice(&status.to_le_bytes());
    out
}

/// v7.39 (round 504) — the terminator that CLIENT_DEPRECATE_EOF substitutes
/// for the trailing EOF: an OK packet whose header is **0xfe**, not 0x00.
///
/// The header matters. In the position where this lands a 0x00-headed packet
/// is a perfectly good ROW whose first column is the empty string, so a
/// client that took the capability reads the terminator as data and then
/// runs off the end of the result set. Measured off MariaDB 11 with the
/// capability taken: `fe 00 00 02 00 00 00`.
pub(crate) fn encode_ok_eof_packet(status: u16) -> Vec<u8> {
    let mut out = encode_ok_packet(status);
    out[0] = 0xfe;
    out
}

/// v7.39 (round 504) — the result-set terminator this client can read.
fn encode_result_terminator(caps: ClientCaps, status: u16) -> Vec<u8> {
    if caps.deprecate_eof() {
        encode_ok_eof_packet(status)
    } else {
        encode_eof_packet(status)
    }
}

// ---- HandshakeV10 packet encode -----------------------------

pub(crate) struct HandshakeV10Greeting {
    pub(crate) protocol_version: u8,
    pub(crate) server_version: String,
    pub(crate) connection_id: u32,
    /// 20-byte scramble (auth-plugin-data parts 1 + 2 combined
    /// without the trailing null byte).
    pub(crate) scramble: Vec<u8>,
    pub(crate) capability_flags: u32,
    pub(crate) character_set: u8,
    pub(crate) status_flags: u16,
    pub(crate) auth_plugin_name: String,
}

pub(crate) fn encode_handshake_v10(g: &HandshakeV10Greeting) -> Vec<u8> {
    debug_assert_eq!(
        g.scramble.len(),
        20,
        "MySQL scramble is fixed at 20 bytes (8 + 12) per spec"
    );
    let mut out = Vec::with_capacity(64 + g.server_version.len() + g.auth_plugin_name.len());
    out.push(g.protocol_version);
    out.extend_from_slice(g.server_version.as_bytes());
    out.push(0); // null-terminator on server_version
    out.extend_from_slice(&g.connection_id.to_le_bytes());
    // auth-plugin-data-part-1 (8 bytes)
    out.extend_from_slice(&g.scramble[..8]);
    out.push(0); // filler
    let caps = g.capability_flags;
    // lower 2 bytes of cap flags
    out.extend_from_slice(&(caps as u16).to_le_bytes());
    out.push(g.character_set);
    out.extend_from_slice(&g.status_flags.to_le_bytes());
    // upper 2 bytes of cap flags
    out.extend_from_slice(&((caps >> 16) as u16).to_le_bytes());
    // length of full auth-plugin-data (server-side length we
    // advertise — 21 = 8 + 12 + 1 null terminator on part 2).
    out.push(21);
    // 10 reserved bytes (all zero) per spec.
    out.extend_from_slice(&[0u8; 10]);
    // auth-plugin-data-part-2: 12 bytes + 1 null terminator =
    // 13 bytes per the v10 spec ("length_of_auth_plugin_data" is
    // max(13, real_len) — we send the real 12 plus null).
    out.extend_from_slice(&g.scramble[8..20]);
    out.push(0);
    // null-terminated auth plugin name (CLIENT_PLUGIN_AUTH).
    out.extend_from_slice(g.auth_plugin_name.as_bytes());
    out.push(0);
    out
}

// ---- HandshakeResponse41 packet parse ------------------------

#[derive(Debug, Clone)]
pub(crate) struct HandshakeResponse41 {
    pub(crate) client_capabilities: u32,
    pub(crate) max_packet_size: u32,
    pub(crate) character_set: u8,
    pub(crate) username: String,
    pub(crate) auth_response: Vec<u8>,
    pub(crate) database: Option<String>,
    pub(crate) auth_plugin_name: Option<String>,
}

pub(crate) fn parse_handshake_response_41(payload: &[u8]) -> Result<HandshakeResponse41, String> {
    let mut p = Cursor::new(payload);
    let caps = p
        .u32_le()
        .ok_or_else(|| "truncated cap flags".to_string())?;
    let max_packet = p
        .u32_le()
        .ok_or_else(|| "truncated max packet size".to_string())?;
    let charset = p.u8().ok_or_else(|| "truncated charset".to_string())?;
    // 23 reserved filler bytes per spec.
    p.skip(23)
        .ok_or_else(|| "truncated reserved filler".to_string())?;
    let username = p
        .null_string()
        .ok_or_else(|| "truncated username".to_string())?;
    // Auth response: length-encoded if CLIENT_PLUGIN_AUTH_LENENC_CLIENT_DATA,
    // 1-byte length if CLIENT_SECURE_CONNECTION, NUL-terminated
    // otherwise. P0-70 supports the modern paths (lenenc + 1-byte).
    let auth_response = if caps & CLIENT_PLUGIN_AUTH_LENENC_CLIENT_DATA != 0 {
        let n = p
            .lenenc_int()
            .ok_or_else(|| "truncated auth_response lenenc".to_string())?;
        if n > 4096 {
            return Err(format!("auth_response oversized: {n} bytes"));
        }
        p.bytes(n as usize)
            .ok_or_else(|| "truncated auth_response payload".to_string())?
    } else if caps & CLIENT_SECURE_CONNECTION != 0 {
        let n = p
            .u8()
            .ok_or_else(|| "truncated auth_response u8".to_string())?;
        p.bytes(n as usize)
            .ok_or_else(|| "truncated auth_response payload".to_string())?
    } else {
        return Err("legacy CLIENT_LONG_PASSWORD auth (pre-4.1) is not supported".to_string());
    };
    let database = if caps & CLIENT_CONNECT_WITH_DB != 0 {
        Some(
            p.null_string()
                .ok_or_else(|| "truncated database name".to_string())?,
        )
    } else {
        None
    };
    let auth_plugin_name = if caps & CLIENT_PLUGIN_AUTH != 0 {
        Some(
            p.null_string()
                .ok_or_else(|| "truncated auth plugin name".to_string())?,
        )
    } else {
        None
    };
    Ok(HandshakeResponse41 {
        client_capabilities: caps,
        max_packet_size: max_packet,
        character_set: charset,
        username,
        auth_response,
        database,
        auth_plugin_name,
    })
}

// ---- ERR packet ---------------------------------------------

pub(crate) fn encode_err_packet(errno: u16, sqlstate: &str, msg: &str) -> Vec<u8> {
    debug_assert_eq!(sqlstate.len(), 5, "SQLSTATE is exactly 5 ASCII chars");
    let mut out = Vec::with_capacity(9 + msg.len());
    out.push(0xff); // ERR header
    out.extend_from_slice(&errno.to_le_bytes());
    out.push(b'#');
    out.extend_from_slice(sqlstate.as_bytes());
    out.extend_from_slice(msg.as_bytes());
    out
}

// ---- packet framing -----------------------------------------

pub(crate) fn write_packet(
    stream: &mut dyn Write,
    seqno: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    if payload.len() > 0x00ff_ffff {
        // Multi-segment packets land in P0-73 (COM_QUERY can
        // send very large LOAD DATA). For P0-70 the surface is
        // tiny — ERR / handshake — so a hard error here is the
        // safe choice.
        return Err(std::io::Error::other(format!(
            "mysqlwire: refusing to send {} bytes — multi-segment send is P0-73",
            payload.len()
        )));
    }
    let len = payload.len() as u32;
    let mut hdr = [0u8; 4];
    hdr[0] = len as u8;
    hdr[1] = (len >> 8) as u8;
    hdr[2] = (len >> 16) as u8;
    hdr[3] = seqno;
    stream.write_all(&hdr)?;
    stream.write_all(payload)?;
    Ok(())
}

pub(crate) fn read_packet(stream: &mut dyn Read) -> std::io::Result<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    let len = u32::from(hdr[0]) | (u32::from(hdr[1]) << 8) | (u32::from(hdr[2]) << 16);
    let seqno = hdr[3];
    let mut payload = vec![0u8; len as usize];
    stream.read_exact(&mut payload)?;
    Ok((seqno, payload))
}

// ---- payload cursor helpers ---------------------------------

pub(crate) struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        let b = *self.buf.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    pub(crate) fn u32_le(&mut self) -> Option<u32> {
        let slice = self.buf.get(self.pos..self.pos + 4)?;
        let v = u32::from_le_bytes(slice.try_into().ok()?);
        self.pos += 4;
        Some(v)
    }

    pub(crate) fn skip(&mut self, n: usize) -> Option<()> {
        if self.pos + n > self.buf.len() {
            return None;
        }
        self.pos += n;
        Some(())
    }

    pub(crate) fn bytes(&mut self, n: usize) -> Option<Vec<u8>> {
        let slice = self.buf.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(slice.to_vec())
    }

    pub(crate) fn null_string(&mut self) -> Option<String> {
        let rest = self.buf.get(self.pos..)?;
        let nul = rest.iter().position(|b| *b == 0)?;
        let s = String::from_utf8(rest[..nul].to_vec()).ok()?;
        self.pos += nul + 1;
        Some(s)
    }

    pub(crate) fn lenenc_int(&mut self) -> Option<u64> {
        // MySQL length-encoded integer: 0..250 = 1 byte; 0xfb =
        // NULL; 0xfc = 2-byte; 0xfd = 3-byte; 0xfe = 8-byte.
        let first = self.u8()?;
        match first {
            0xfb => Some(0), // treat NULL as zero — caller decides if NULL is legal
            0xfc => {
                let slice = self.buf.get(self.pos..self.pos + 2)?;
                let v = u16::from_le_bytes(slice.try_into().ok()?);
                self.pos += 2;
                Some(u64::from(v))
            }
            0xfd => {
                let slice = self.buf.get(self.pos..self.pos + 3)?;
                let mut bytes = [0u8; 4];
                bytes[..3].copy_from_slice(slice);
                let v = u32::from_le_bytes(bytes);
                self.pos += 3;
                Some(u64::from(v))
            }
            0xfe => {
                let slice = self.buf.get(self.pos..self.pos + 8)?;
                let v = u64::from_le_bytes(slice.try_into().ok()?);
                self.pos += 8;
                Some(v)
            }
            n => Some(u64::from(n)),
        }
    }
}

// ---- scramble / version helpers -----------------------------

fn server_version_string() -> String {
    // v7.39 — one constant, shared with `@@version`, `SHOW VARIABLES`
    // and `version()`. This used to advertise `8.0.0-spg-v…` while
    // `@@version` said `8.0.35-spg` and `version()` said
    // `PostgreSQL 18.6 (spg)`: three answers on one wire. The 8.0 note
    // that used to sit here said the lineage was chosen so caching_sha2
    // clients would not downgrade -- 9.7.2 is a later 8.0+ lineage and
    // keeps that property while naming the release SPG is actually
    // measured against.
    String::from(spg_engine::MYSQL_SERVER_VERSION)
}

/// Generate a deterministic 20-byte scramble from a seed. xorshift64*
/// is enough randomness for the pre-auth nonce (the auth proof
/// itself binds the password); this avoids pulling `rand` and
/// keeps replays reproducible inside one process for the e2e
/// tests.
pub(crate) fn generate_scramble(seed: u32) -> Vec<u8> {
    let mut state: u64 = u64::from(seed)
        .wrapping_mul(2862933555777941757)
        .wrapping_add(3037000493);
    if state == 0 {
        state = 0x9E37_79B9_7F4A_7C15;
    }
    let mut out = Vec::with_capacity(20);
    while out.len() < 20 {
        // xorshift64*
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let v = state.wrapping_mul(0x2545F4914F6CDD1D);
        for byte in v.to_le_bytes() {
            if out.len() == 20 {
                break;
            }
            // Stay in the printable ASCII range to match what
            // real MySQL servers send (and to make handshake
            // dumps human-readable in e2e logs).
            out.push(((byte % (0x7e - 0x21)) + 0x21).max(0x21));
        }
    }
    out
}

// ---- unit tests ----------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_v10_round_trip_through_cursor() {
        let g = HandshakeV10Greeting {
            protocol_version: 10,
            server_version: "9.7.2-spg-vtest".to_string(),
            connection_id: 42,
            scramble: vec![b'a'; 20],
            capability_flags: SERVER_CAPABILITIES,
            character_set: CHARSET_UTF8MB4,
            status_flags: SERVER_STATUS_AUTOCOMMIT,
            auth_plugin_name: AUTH_PLUGIN_NATIVE.to_string(),
        };
        let bytes = encode_handshake_v10(&g);
        // Re-parse the byte string to make sure each field is
        // where the spec says it should be.
        let mut p = Cursor::new(&bytes);
        assert_eq!(p.u8().unwrap(), 10);
        assert_eq!(p.null_string().unwrap(), "9.7.2-spg-vtest");
        assert_eq!(p.u32_le().unwrap(), 42);
        let scramble_pt1 = p.bytes(8).unwrap();
        assert_eq!(scramble_pt1, vec![b'a'; 8]);
        assert_eq!(p.u8().unwrap(), 0); // filler
        let cap_lo = u32::from(p.u8().unwrap()) | (u32::from(p.u8().unwrap()) << 8);
        let _charset = p.u8().unwrap();
        let _status = p.u8().unwrap();
        let _status_hi = p.u8().unwrap();
        let cap_hi = u32::from(p.u8().unwrap()) | (u32::from(p.u8().unwrap()) << 8);
        let recovered_caps = cap_lo | (cap_hi << 16);
        assert_eq!(recovered_caps, SERVER_CAPABILITIES);
        assert_eq!(p.u8().unwrap(), 21); // auth_plugin_data_len
        p.skip(10).unwrap(); // reserved zeros
        let scramble_pt2 = p.bytes(12).unwrap();
        assert_eq!(scramble_pt2, vec![b'a'; 12]);
        assert_eq!(p.u8().unwrap(), 0); // null after part-2
        assert_eq!(p.null_string().unwrap(), AUTH_PLUGIN_NATIVE);
    }

    #[test]
    fn handshake_response_41_parses_minimal_payload() {
        // Build the smallest valid HandshakeResponse41 by hand:
        // CLIENT_PROTOCOL_41 + CLIENT_SECURE_CONNECTION +
        // CLIENT_PLUGIN_AUTH, no DB / no connect-attrs.
        let caps = CLIENT_PROTOCOL_41 | CLIENT_SECURE_CONNECTION | CLIENT_PLUGIN_AUTH;
        let mut payload = Vec::new();
        payload.extend_from_slice(&caps.to_le_bytes());
        payload.extend_from_slice(&16_777_215u32.to_le_bytes()); // max_packet
        payload.push(CHARSET_UTF8MB4);
        payload.extend_from_slice(&[0u8; 23]); // reserved filler
        payload.extend_from_slice(b"root\0");
        payload.push(0); // auth_response length = 0 (no password)
        payload.extend_from_slice(b"mysql_native_password\0");
        let parsed = parse_handshake_response_41(&payload).unwrap();
        assert_eq!(parsed.client_capabilities, caps);
        assert_eq!(parsed.username, "root");
        assert!(parsed.auth_response.is_empty());
        assert_eq!(
            parsed.auth_plugin_name.as_deref(),
            Some("mysql_native_password")
        );
        assert!(parsed.database.is_none());
    }

    #[test]
    fn handshake_response_41_with_db_and_password() {
        let caps = CLIENT_PROTOCOL_41
            | CLIENT_SECURE_CONNECTION
            | CLIENT_PLUGIN_AUTH
            | CLIENT_CONNECT_WITH_DB;
        let mut payload = Vec::new();
        payload.extend_from_slice(&caps.to_le_bytes());
        payload.extend_from_slice(&16_777_215u32.to_le_bytes());
        payload.push(CHARSET_UTF8MB4);
        payload.extend_from_slice(&[0u8; 23]);
        payload.extend_from_slice(b"alice\0");
        payload.push(20); // 20-byte auth_response
        payload.extend_from_slice(&[0xab; 20]);
        payload.extend_from_slice(b"mydb\0");
        payload.extend_from_slice(b"mysql_native_password\0");
        let parsed = parse_handshake_response_41(&payload).unwrap();
        assert_eq!(parsed.username, "alice");
        assert_eq!(parsed.auth_response.len(), 20);
        assert_eq!(parsed.database.as_deref(), Some("mydb"));
    }

    #[test]
    fn err_packet_layout_matches_spec() {
        let bytes = encode_err_packet(1043, "08S01", "bad handshake");
        assert_eq!(bytes[0], 0xff);
        assert_eq!(&bytes[1..3], &1043u16.to_le_bytes());
        assert_eq!(bytes[3], b'#');
        assert_eq!(&bytes[4..9], b"08S01");
        assert_eq!(&bytes[9..], b"bad handshake");
    }

    #[test]
    fn lenenc_int_decodes_all_four_widths() {
        // 1-byte
        let mut p = Cursor::new(&[42u8]);
        assert_eq!(p.lenenc_int(), Some(42));
        // 2-byte (0xfc prefix)
        let mut p = Cursor::new(&[0xfc, 0x39, 0x30]);
        assert_eq!(p.lenenc_int(), Some(12345));
        // 3-byte (0xfd prefix)
        let mut p = Cursor::new(&[0xfd, 0x40, 0xe2, 0x01]);
        assert_eq!(p.lenenc_int(), Some(123456));
        // 8-byte (0xfe prefix)
        let mut p = Cursor::new(&[0xfe, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe]);
        assert_eq!(p.lenenc_int(), Some(0xfedc_ba98_7654_3210));
    }

    #[test]
    fn scramble_is_deterministic_per_seed_and_printable_ascii() {
        let s1 = generate_scramble(42);
        let s2 = generate_scramble(42);
        assert_eq!(s1, s2, "same seed → same scramble");
        assert_eq!(s1.len(), 20);
        for b in &s1 {
            assert!(
                (0x21..=0x7e).contains(b),
                "scramble byte {b:#x} outside printable ASCII"
            );
        }
        let s_other = generate_scramble(43);
        assert_ne!(s1, s_other, "different seed → different scramble");
    }
}
