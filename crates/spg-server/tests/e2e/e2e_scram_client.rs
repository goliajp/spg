//! A PostgreSQL-wire client that logs in with SCRAM-SHA-256, the way
//! modern drivers do, for pins that need an authenticated session.

use crate::common;
use spg_crypto::{base64, hmac, pbkdf2, sha256};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn pg_msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("pg header");
    let ty = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (ty, body)
}

pub(crate) fn send_startup(s: &mut TcpStream, user: &str) {
    send_startup_with(s, user, &[]);
}

/// [`send_startup`], asking for `params` too.
fn send_startup_with(s: &mut TcpStream, user: &str, params: &[(&str, &str)]) {
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0");
    body.extend_from_slice(user.as_bytes());
    body.push(0);
    for part in params.iter().flat_map(|(k, v)| [k, v]) {
        body.extend_from_slice(part.as_bytes());
        body.push(0);
    }
    body.push(0);
    let total = (body.len() + 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
}

pub(crate) fn send_typed(s: &mut TcpStream, ty: u8, body: &[u8]) {
    let mut out = Vec::new();
    out.push(ty);
    out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(body);
    s.write_all(&out).unwrap();
}

/// Full SCRAM-SHA-256 login (the same protocol modern PG drivers run).
pub(crate) fn scram_login(addr: &str, user: &str, password: &str) -> TcpStream {
    try_scram_login(addr, user, password)
        .unwrap_or_else(|e| panic!("SCRAM login failed for {user}: {e}"))
}

/// [`scram_login`], answering a refusal as `CODE message`.
pub(crate) fn try_scram_login(addr: &str, user: &str, password: &str) -> Result<TcpStream, String> {
    login_with(addr, user, password, &[]).map(|(s, _)| s)
}

/// [`try_scram_login`], the startup packet asking for `params`; with the
/// WARNINGs and NOTICEs the login raised.
pub(crate) fn login_with(
    addr: &str,
    user: &str,
    password: &str,
    params: &[(&str, &str)],
) -> Result<(TcpStream, Vec<String>), String> {
    let refused = |body: &[u8]| {
        let field = |t: u8| {
            body.split(|c| *c == 0)
                .find(|f| f.first() == Some(&t))
                .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
                .unwrap_or_default()
        };
        format!("{} {}", field(b'C'), field(b'M'))
    };
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    send_startup_with(&mut s, user, params);
    let mut raised = Vec::new();
    let (ty, body) = pg_msg(&mut s);
    if ty == b'E' {
        return Err(refused(&body));
    }
    assert_eq!(ty, b'R', "expected auth request");
    let subtype = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
    // a `trust` line asks for nothing
    if subtype == 0 {
        loop {
            let (ty, body) = pg_msg(&mut s);
            match ty {
                b'Z' => return Ok((s, raised)),
                b'N' => raised.push(refused(&body)),
                b'E' => return Err(refused(&body)),
                _ => {}
            }
        }
    }
    assert_eq!(subtype, 10, "expected AuthenticationSASL");
    let client_nonce = "r251-client-nonce";
    let client_first_bare = format!("n={user},r={client_nonce}");
    let client_first = format!("n,,{client_first_bare}");
    let mut p1 = Vec::new();
    p1.extend_from_slice(b"SCRAM-SHA-256\0");
    p1.extend_from_slice(&(client_first.len() as i32).to_be_bytes());
    p1.extend_from_slice(client_first.as_bytes());
    send_typed(&mut s, b'p', &p1);
    let (ty, body) = pg_msg(&mut s);
    assert_eq!(ty, b'R');
    assert_eq!(u32::from_be_bytes([body[0], body[1], body[2], body[3]]), 11);
    let server_first = std::str::from_utf8(&body[4..]).unwrap().to_string();
    let (mut combined_nonce, mut salt_b64, mut iters) = (String::new(), String::new(), 0u32);
    for attr in server_first.split(',') {
        if let Some(v) = attr.strip_prefix("r=") {
            combined_nonce = v.to_string();
        } else if let Some(v) = attr.strip_prefix("s=") {
            salt_b64 = v.to_string();
        } else if let Some(v) = attr.strip_prefix("i=") {
            iters = v.parse().unwrap();
        }
    }
    let salt = base64::decode(&salt_b64).unwrap();
    let client_final_without_proof = format!("c=biws,r={combined_nonce}");
    let auth_message = format!("{client_first_bare},{server_first},{client_final_without_proof}");
    let salted = pbkdf2::pbkdf2_sha256_32(password.as_bytes(), &salt, iters);
    let client_key = hmac::hmac_sha256(&salted, b"Client Key");
    let stored_key = sha256::hash(&client_key);
    let client_signature = hmac::hmac_sha256(&stored_key, auth_message.as_bytes());
    let mut client_proof = [0u8; 32];
    for (i, p) in client_proof.iter_mut().enumerate() {
        *p = client_key[i] ^ client_signature[i];
    }
    let client_final = format!(
        "{client_final_without_proof},p={}",
        base64::encode(&client_proof)
    );
    send_typed(&mut s, b'p', client_final.as_bytes());
    loop {
        let (ty, body) = pg_msg(&mut s);
        match ty {
            b'Z' => return Ok((s, raised)),
            b'N' => raised.push(refused(&body)),
            b'E' => return Err(refused(&body)),
            _ => {}
        }
    }
}
