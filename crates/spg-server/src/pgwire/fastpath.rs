//! The protocol's fastpath function call (`F`), which libpq's large-object
//! interface makes — and pg_dump with it, to read and write large objects.
//! The call names a function by OID with its arguments as Bind carries
//! them; it runs as `SELECT f($1, …)` through Parse, Bind and Execute, and
//! its one value goes back as a FunctionCallResponse (`V`).

use std::collections::HashMap;
use std::sync::Arc;

use super::{
    BindError, Portal, PreparedStmt, Role, ServerState, drain_notices, engine_error_to_wire,
    handle_bind, handle_execute, handle_parse, send_error, send_msg, send_ready_for_query,
};

/// The statement and portal a call runs under, apart from the client's.
const NAME: &str = "\u{1}fastpath";

/// `F`: run the call, answer `V` or an error, then ReadyForQuery.
#[allow(clippy::too_many_arguments)]
pub(super) fn call(
    body: &[u8],
    prepared: &mut HashMap<String, PreparedStmt>,
    portals: &mut HashMap<String, Portal>,
    settings: &HashMap<String, String>,
    wbuf: &mut Vec<u8>,
    state: &Arc<ServerState>,
    role: Role,
    tx_state: &mut u8,
    conn_state: &Arc<crate::ConnState>,
) -> std::io::Result<()> {
    let answered = run(
        body, prepared, portals, settings, state, role, tx_state, conn_state,
    );
    prepared.remove(NAME);
    portals.remove(NAME);
    drain_notices(state, wbuf)?;
    match answered {
        Ok(value) => {
            let mut v = Vec::with_capacity(4 + value.as_ref().map_or(0, Vec::len));
            match value {
                Some(bytes) => {
                    let len = i32::try_from(bytes.len()).map_err(std::io::Error::other)?;
                    v.extend_from_slice(&len.to_be_bytes());
                    v.extend_from_slice(&bytes);
                }
                None => v.extend_from_slice(&(-1i32).to_be_bytes()),
            }
            send_msg(wbuf, b'V', &v)?;
        }
        Err((sqlstate, msg)) => send_error(wbuf, &sqlstate, &msg)?,
    }
    send_ready_for_query(wbuf, *tx_state)
}

type Refusal = (std::borrow::Cow<'static, str>, String);

#[allow(clippy::too_many_arguments)]
fn run(
    body: &[u8],
    prepared: &mut HashMap<String, PreparedStmt>,
    portals: &mut HashMap<String, Portal>,
    settings: &HashMap<String, String>,
    state: &Arc<ServerState>,
    role: Role,
    tx_state: &mut u8,
    conn_state: &Arc<crate::ConnState>,
) -> Result<Option<Vec<u8>>, Refusal> {
    let malformed = || {
        (
            std::borrow::Cow::Borrowed("08P01"),
            String::from("invalid fastpath function call message"),
        )
    };
    let oid = u32::from_be_bytes(
        body.get(..4)
            .ok_or_else(malformed)?
            .try_into()
            .map_err(|_| malformed())?,
    );
    let target = crate::handles::read(state)
        .map_err(|_| {
            (
                std::borrow::Cow::Borrowed("XX000"),
                String::from("engine lock poisoned"),
            )
        })?
        .seeing_tx(conn_state.tx_id, |e| e.fastpath_function(oid));
    let (function, types, _) = target.ok_or_else(|| {
        (
            std::borrow::Cow::Borrowed("42883"),
            format!("function with OID {oid} does not exist"),
        )
    })?;
    // Parse: `SELECT f($1, …)`, each parameter of the type the function takes
    let params: Vec<String> = (1..=types.len()).map(|i| format!("${i}")).collect();
    let mut parse = Vec::new();
    push_cstring(&mut parse, NAME);
    push_cstring(
        &mut parse,
        &format!("SELECT {function}({})", params.join(", ")),
    );
    parse.extend_from_slice(
        &i16::try_from(types.len())
            .map_err(|_| malformed())?
            .to_be_bytes(),
    );
    for t in &types {
        parse.extend_from_slice(&t.to_be_bytes());
    }
    handle_parse(&parse, prepared, state, conn_state.tx_id, &mut None)?;
    // Bind: the call carries formats and values as Bind does, then its
    // own result format, which is Bind's single one
    let rest = &body[4..];
    let result_format = rest
        .get(rest.len().saturating_sub(2)..)
        .ok_or_else(malformed)?;
    let mut bind = Vec::new();
    push_cstring(&mut bind, NAME);
    push_cstring(&mut bind, NAME);
    bind.extend_from_slice(&rest[..rest.len() - 2]);
    bind.extend_from_slice(&1i16.to_be_bytes());
    bind.extend_from_slice(result_format);
    let user_type = |oid| {
        crate::handles::read(state)
            .ok()
            .and_then(|mut e| e.seeing_tx(conn_state.tx_id, |e| e.wire_type_of_oid(oid)))
    };
    let (portal, bound) = handle_bind(&bind, prepared, &user_type).map_err(|e| match e {
        BindError::Protocol(msg) => (std::borrow::Cow::Borrowed("08P01"), msg),
        BindError::Value(e) => {
            let (sqlstate, msg) = engine_error_to_wire(&e);
            (std::borrow::Cow::Owned(sqlstate.into_owned()), msg)
        }
    })?;
    portals.insert(portal, bound);
    let mut execute = Vec::new();
    push_cstring(&mut execute, NAME);
    execute.extend_from_slice(&0i32.to_be_bytes());
    let mut out = Vec::new();
    handle_execute(
        &execute, portals, prepared, settings, &mut out, state, role, tx_state, conn_state, None,
    )
    .map_err(|(code, msg, _)| (code, msg))?;
    Ok(first_value(&out))
}

fn push_cstring(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

/// The first column of the first DataRow among the messages in `out`.
fn first_value(out: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    while at + 5 <= out.len() {
        let len = u32::from_be_bytes(out[at + 1..at + 5].try_into().ok()?) as usize;
        let body = out.get(at + 5..at + 1 + len)?;
        if out[at] == b'D' && body.len() >= 6 {
            let n = i32::from_be_bytes(body[2..6].try_into().ok()?);
            return usize::try_from(n)
                .ok()
                .and_then(|n| body.get(6..6 + n))
                .map(<[u8]>::to_vec);
        }
        at += 1 + len;
    }
    None
}
