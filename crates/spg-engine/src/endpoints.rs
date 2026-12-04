//! The two ends of the session's connection, for `inet_client_addr()`,
//! `inet_client_port()`, `inet_server_addr()` and `inet_server_port()`.
//! A session the server never told (an embedded engine, which has no
//! socket) answers NULL, as PostgreSQL does over a Unix socket.

use alloc::string::String;

use spg_storage::{DataType, Value};

use crate::Engine;

/// The client and the server end: an address as text and a port.
#[derive(Debug, Clone, Default)]
pub(crate) struct Ends {
    client: Option<(String, u16)>,
    server: Option<(String, u16)>,
}

impl Engine {
    /// Record the connection's client and server ends for this session.
    pub fn set_connection_endpoints(
        &mut self,
        client: Option<(String, u16)>,
        server: Option<(String, u16)>,
    ) {
        let id = self.session_id();
        self.shared
            .endpoints
            .lock()
            .insert(id, Ends { client, server });
    }

    /// The client's address as text, if the server recorded one.
    pub(crate) fn client_address(&self) -> Option<String> {
        let ends = self.shared.endpoints.lock();
        ends.get(&self.session_id())
            .and_then(|e| e.client.as_ref())
            .map(|(addr, _)| addr.clone())
    }

    /// What one of the four functions answers.
    pub(crate) fn connection_endpoint(&self, function: &str) -> Value<'static> {
        let ends = self
            .shared
            .endpoints
            .lock()
            .get(&self.session_id())
            .cloned();
        let end = ends.and_then(|e| match function {
            "inet_client_addr" | "inet_client_port" => e.client,
            _ => e.server,
        });
        let Some((addr, port)) = end else {
            return Value::Null;
        };
        if function.ends_with("_port") {
            Value::Int(i32::from(port))
        } else {
            crate::conversions::coerce_value(Value::text(addr.as_str()), DataType::Inet, "", 0)
                .unwrap_or(Value::Null)
        }
    }
}
