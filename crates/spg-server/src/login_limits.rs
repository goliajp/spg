//! What keeps a role that authenticated from logging in: NOLOGIN, a
//! password past VALID UNTIL, and CONNECTION LIMIT. Every wire asks the
//! same question and words the answer its own way.

use std::sync::Arc;

use spg_engine::Engine;

use crate::mysqlwire::{HandshakeResponse41, encode_err_packet};
use crate::{ConnState, ServerState};

pub(crate) enum Refusal {
    NoLogin,
    /// VALID UNTIL has passed: refused as a wrong password is.
    Expired,
    /// CONNECTION LIMIT, which this login would exceed.
    TooMany(i32),
}

/// Why `user`, logging in as `me` (once registered), may not.
/// `password_checked`: VALID UNTIL bounds a password, so a login that gave
/// none is not held to it.
pub(crate) fn refusal(
    state: &ServerState,
    user: &str,
    me: Option<&Arc<ConnState>>,
    password_checked: bool,
) -> Option<Refusal> {
    let engine = crate::handles::read(state).ok()?;
    let rec = engine.users().get(user)?;
    let now_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX));
    if password_checked && rec.flags.valid_until.is_some_and(|t| t < now_us) {
        return Some(Refusal::Expired);
    }
    if !rec.can_login {
        return Some(Refusal::NoLogin);
    }
    let limit = rec.flags.conn_limit;
    if rec.superuser || limit < 0 {
        return None;
    }
    let others = state.connections.read().map_or(0, |conns| {
        conns
            .iter()
            .filter(|c| me.is_none_or(|me| !Arc::ptr_eq(c, me)) && c.user == user)
            .count()
    });
    (others >= usize::try_from(limit).unwrap_or(0)).then_some(Refusal::TooMany(limit))
}

/// The error packet for a role that authenticated but may not log in:
/// NOLOGIN as a locked account, CONNECTION LIMIT as `max_user_connections`,
/// a database it named without a privilege in it (asked of a `verified`
/// login only) as 1044.
pub(crate) fn mysql_refusal(
    state: &ServerState,
    login: &HandshakeResponse41,
    verified: bool,
) -> Option<Vec<u8>> {
    let (user, db) = (login.username.as_str(), login.database.as_deref());
    // a role on record means a password was asked for
    let Some(why) = refusal(state, user, None, true) else {
        return mysql_database_refusal(state, user, db, verified);
    };
    Some(match why {
        Refusal::Expired => {
            encode_err_packet(1045, "28000", &format!("Access denied for user '{user}'"))
        }
        Refusal::NoLogin => encode_err_packet(
            3118,
            "HY000",
            &format!("Access denied for user '{user}'. Account is locked."),
        ),
        Refusal::TooMany(n) => encode_err_packet(
            1226,
            "42000",
            &format!(
                "User '{user}' has exceeded the 'max_user_connections' resource (current value: {n})"
            ),
        ),
    })
}

/// A database named at a MySQL login that the account holds no privilege
/// in: MySQL's 1044. An unverified (open-mode) login is the superuser.
fn mysql_database_refusal(
    state: &ServerState,
    user: &str,
    db: Option<&str>,
    verified: bool,
) -> Option<Vec<u8>> {
    let db = db.filter(|d| verified && !d.is_empty())?;
    let engine = crate::handles::read(state).ok()?;
    let refused = !engine.mysql_database_open_to(user, db);
    refused.then(|| encode_err_packet(1044, "42000", &Engine::mysql_database_denied(user, db)))
}

/// The PostgreSQL wire's SQLSTATE and sentence for a refusal.
pub(crate) fn pg(
    state: &ServerState,
    user: &str,
    me: &Arc<ConnState>,
    password_checked: bool,
) -> Option<(&'static str, String)> {
    Some(match refusal(state, user, Some(me), password_checked)? {
        Refusal::Expired => (
            "28P01",
            format!("password authentication failed for user \"{user}\""),
        ),
        Refusal::NoLogin => (
            "28000",
            format!("role \"{user}\" is not permitted to log in"),
        ),
        Refusal::TooMany(_) => ("53300", format!("too many connections for role \"{user}\"")),
    })
}

/// The native wire's sentence for a refusal of a login that gave a
/// password.
pub(crate) fn native(state: &ServerState, user: &str) -> Option<String> {
    Some(match refusal(state, user, None, true)? {
        Refusal::Expired => String::from("AUTH: invalid credentials"),
        Refusal::NoLogin => format!("role \"{user}\" is not permitted to log in"),
        Refusal::TooMany(_) => format!("too many connections for role \"{user}\""),
    })
}

/// Why the database a startup packet names may not be opened, as
/// PostgreSQL says it once the login is accepted. A packet that names
/// none is in the datadir's own database.
pub(crate) fn database_refusal(
    state: &ServerState,
    params: &[(String, String)],
) -> Option<(&'static str, String)> {
    let (_, name) = params.iter().find(|(k, _)| k == "database")?;
    if name.is_empty() {
        return None;
    }
    crate::handles::read(state).ok()?.database_refusal(name)
}
