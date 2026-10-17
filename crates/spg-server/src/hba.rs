//! `pg_hba.conf`-style rules (`SPG_HBA_FILE`) in PostgreSQL 18's shape:
//! `local` / `host` / `hostssl` / `hostnossl`, comma lists of databases and
//! users, `addr/len`, `addr mask` or `all`, and trust / reject /
//! scram-sha-256 / password. The first matching line decides, a failure
//! under it is a refusal; no file means no rules.

use std::net::IpAddr;

/// What a matching rule says to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Method {
    /// Let the connection in with no credential.
    Trust,
    /// Refuse it, with PostgreSQL's own message.
    Reject,
    /// Demand SCRAM-SHA-256.
    Scram,
    /// Demand a cleartext password.
    Password,
}

impl Method {
    fn parse(w: &str) -> Option<Self> {
        match w.to_ascii_lowercase().as_str() {
            "trust" => Some(Self::Trust),
            "reject" => Some(Self::Reject),
            "scram-sha-256" => Some(Self::Scram),
            "password" => Some(Self::Password),
            _ => None,
        }
    }
}

/// Which kind of connection a line applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnType {
    /// A unix socket, which SPG has none of: parsed, never matched.
    Local,
    /// Any TCP connection.
    Host,
    /// TCP with TLS, and without.
    HostSsl,
    HostNoSsl,
}

#[derive(Debug, Clone)]
pub(crate) struct Rule {
    pub(crate) line: usize,
    pub(crate) conn: ConnType,
    pub(crate) databases: Vec<String>,
    pub(crate) users: Vec<String>,
    /// `None` for a `local` line; otherwise the network this applies to,
    /// and whether it was written `all`.
    pub(crate) net: Option<(IpAddr, u8)>,
    pub(crate) all: bool,
    pub(crate) method: Method,
}

/// A parsed file. Empty means "no rules", which is not the same as
/// "reject everything" — see the module note.
#[derive(Debug, Clone, Default)]
pub struct Hba {
    rules: Vec<Rule>,
}

fn parse_net(tok: &str) -> Option<(IpAddr, u8)> {
    // `samehost` and `samenet` need the server's own addresses, which
    // this does not have; `all` is everything.
    if tok.eq_ignore_ascii_case("all") {
        return Some((IpAddr::from([0u8, 0, 0, 0]), 0));
    }
    let (addr, bits) = tok.split_once('/')?;
    let ip: IpAddr = addr.parse().ok()?;
    let len: u8 = bits.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    (len <= max).then_some((ip, len))
}

fn in_net(peer: IpAddr, (net, bits): (IpAddr, u8)) -> bool {
    // `all` — a zero-length prefix matches every address of any family,
    // which is what PostgreSQL's `all` keyword means.
    if bits == 0 && net == IpAddr::from([0u8, 0, 0, 0]) {
        return true;
    }
    match (peer, net) {
        (IpAddr::V4(p), IpAddr::V4(n)) => {
            let (p, n) = (u32::from(p), u32::from(n));
            bits == 0 || (p ^ n) >> (32 - u32::from(bits)) == 0
        }
        (IpAddr::V6(p), IpAddr::V6(n)) => {
            let (p, n) = (u128::from(p), u128::from(n));
            bits == 0 || (p ^ n) >> (128 - u32::from(bits)) == 0
        }
        // a listener on `::` reports `::ffff:127.0.0.1` for a client that
        // dialled `127.0.0.1`, which `127.0.0.1/32` matches; and the reverse
        (IpAddr::V6(p), IpAddr::V4(_)) => p
            .to_ipv4_mapped()
            .is_some_and(|v4| in_net(IpAddr::V4(v4), (net, bits))),
        (IpAddr::V4(_), IpAddr::V6(n)) => n
            .to_ipv4_mapped()
            .is_some_and(|v4| in_net(peer, (IpAddr::V4(v4), bits.saturating_sub(96)))),
    }
}

fn matches_name(patterns: &[String], name: &str) -> bool {
    patterns
        .iter()
        .any(|p| p == "all" || p.eq_ignore_ascii_case(name))
}

/// The prefix length a netmask spells, when its bits are contiguous.
fn mask_len(mask: &str) -> Option<u8> {
    let bits = match mask.parse::<IpAddr>().ok()? {
        IpAddr::V4(m) => u128::from(u32::from(m)) << 96,
        IpAddr::V6(m) => u128::from(m),
    };
    let len = bits.leading_ones();
    (bits.checked_shl(len).unwrap_or(0) == 0).then(|| u8::try_from(len).ok())?
}

impl Hba {
    /// Parse a file's text. A malformed line is an error, not a skip: a
    /// typo read as "no rule" is how a `reject` stops rejecting.
    ///
    /// # Errors
    /// Returns the line number and what was wrong with it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut rules = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split_whitespace().collect();
            let lineno = n + 1;
            let conn = match f.first().map(|s| s.to_ascii_lowercase()) {
                Some(ref s) if s == "local" => ConnType::Local,
                Some(ref s) if s == "host" => ConnType::Host,
                Some(ref s) if s == "hostssl" => ConnType::HostSsl,
                Some(ref s) if s == "hostnossl" => ConnType::HostNoSsl,
                other => {
                    return Err(format!(
                        "line {lineno}: expected local/host/hostssl/hostnossl, found {}",
                        other.unwrap_or_default()
                    ));
                }
            };
            let local = conn == ConnType::Local;
            // `addr mask` takes the place of `addr/len`
            let masked = !local
                && f.get(3).is_some_and(|a| !a.contains('/'))
                && f.get(4).and_then(|m| mask_len(m)).is_some();
            let want = if local { 4 } else { 5 + usize::from(masked) };
            if f.len() < want {
                return Err(format!(
                    "line {lineno}: expected {want} fields, found {}",
                    f.len()
                ));
            }
            let net =
                if local {
                    None
                } else {
                    let tok = if masked {
                        format!("{}/{}", f[3], mask_len(f[4]).unwrap_or(0))
                    } else {
                        f[3].to_string()
                    };
                    Some(parse_net(&tok).ok_or_else(|| {
                        format!("line {lineno}: {:?} is not an address/prefix", f[3])
                    })?)
                };
            let method_tok = f[want - 1];
            let method = Method::parse(method_tok).ok_or_else(|| {
                format!(
                    "line {lineno}: authentication method {method_tok:?} is not one SPG \
                     performs (trust, reject, scram-sha-256, password)"
                )
            })?;
            let list = |t: &str| t.split(',').map(String::from).collect();
            rules.push(Rule {
                line: lineno,
                conn,
                databases: list(f[1]),
                users: list(f[2]),
                net,
                all: !local && f[3].eq_ignore_ascii_case("all"),
                method,
            });
        }
        Ok(Self { rules })
    }

    pub(crate) fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// Is the file empty of rules?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The method for this connection, or `None` when no line matches
    /// (refused too, with a message that says so).
    #[must_use]
    pub fn method_for(
        &self,
        peer: IpAddr,
        database: &str,
        user: &str,
        tls: bool,
    ) -> Option<Method> {
        self.rules
            .iter()
            .find(|r| {
                let conn_ok = match r.conn {
                    // SPG has no unix socket, so a `local` line never
                    // matches a connection that got here.
                    ConnType::Local => false,
                    ConnType::Host => true,
                    ConnType::HostSsl => tls,
                    ConnType::HostNoSsl => !tls,
                };
                conn_ok
                    && matches_name(&r.databases, database)
                    && matches_name(&r.users, user)
                    && r.net.is_some_and(|n| in_net(peer, n))
            })
            .map(|r| r.method)
    }
}

#[cfg(test)]
mod tests {
    use super::{Hba, Method};
    use std::net::IpAddr;

    fn ip(s: &str) -> IpAddr {
        s.parse().expect("addr")
    }

    /// The file PostgreSQL 18.4 ships, read off a live one, parses and
    /// matches the way it reads.
    #[test]
    fn the_shipped_postgres_file_parses_and_matches() {
        let hba = Hba::parse(
            "# comment\n\
             \n\
             local   all   all                    trust\n\
             host    all   all   127.0.0.1/32     trust\n\
             host    all   all   ::1/128          trust\n\
             host    all   all   all              scram-sha-256\n",
        )
        .expect("parses");
        assert!(!hba.is_empty());
        // The loopback lines win for loopback...
        assert_eq!(
            hba.method_for(ip("127.0.0.1"), "spg", "admin", false),
            Some(Method::Trust)
        );
        assert_eq!(
            hba.method_for(ip("::1"), "spg", "admin", false),
            Some(Method::Trust)
        );
        // ...and everything else falls to the catch-all.
        assert_eq!(
            hba.method_for(ip("10.1.2.3"), "spg", "admin", false),
            Some(Method::Scram)
        );
        // A `local` line never matches: SPG has no unix socket, so a
        // connection that reaches here came over TCP.
        assert_eq!(
            Hba::parse("local all all trust")
                .expect("parses")
                .method_for(ip("127.0.0.1"), "spg", "admin", false),
            None
        );
    }

    /// The first match decides, and a `reject` above a permissive line
    /// wins. This is what makes the file a security control rather than
    /// a suggestion -- fallthrough would make the file say the opposite
    /// of what it reads like.
    #[test]
    fn the_first_matching_line_decides() {
        let hba = Hba::parse(
            "host all all 127.0.0.1/32 reject\n\
             host all all all          trust\n",
        )
        .expect("parses");
        assert_eq!(
            hba.method_for(ip("127.0.0.1"), "spg", "admin", false),
            Some(Method::Reject)
        );
        assert_eq!(
            hba.method_for(ip("10.0.0.1"), "spg", "admin", false),
            Some(Method::Trust)
        );
        // And a connection matching NOTHING gets nothing, which the
        // caller turns into PostgreSQL's "no pg_hba.conf entry" error.
        assert_eq!(
            Hba::parse("host all all 10.0.0.0/8 trust")
                .expect("parses")
                .method_for(ip("127.0.0.1"), "spg", "admin", false),
            None
        );
    }

    /// `hostssl` and `hostnossl` split on whether TLS is up.
    #[test]
    fn the_ssl_variants_split_on_tls() {
        let hba = Hba::parse(
            "hostssl   all all all scram-sha-256\n\
             hostnossl all all all reject\n",
        )
        .expect("parses");
        assert_eq!(
            hba.method_for(ip("10.0.0.1"), "spg", "u", true),
            Some(Method::Scram)
        );
        assert_eq!(
            hba.method_for(ip("10.0.0.1"), "spg", "u", false),
            Some(Method::Reject)
        );
    }

    /// A database or user name narrows the line, and `all` does not.
    #[test]
    fn a_named_database_or_user_narrows_the_line() {
        let hba = Hba::parse(
            "host app  alice 0.0.0.0/0 trust\n\
             host all  all   0.0.0.0/0 reject\n",
        )
        .expect("parses");
        assert_eq!(
            hba.method_for(ip("10.0.0.1"), "app", "alice", false),
            Some(Method::Trust)
        );
        // Right user, wrong database.
        assert_eq!(
            hba.method_for(ip("10.0.0.1"), "other", "alice", false),
            Some(Method::Reject)
        );
        // Right database, wrong user.
        assert_eq!(
            hba.method_for(ip("10.0.0.1"), "app", "bob", false),
            Some(Method::Reject)
        );
    }

    /// An IPv4 client arriving on a dual-stack listener reports
    /// `::ffff:127.0.0.1`. A file that says `127.0.0.1/32` has to match
    /// it, or the rule silently never fires -- which for a `reject`
    /// line means the thing it was written to stop gets in.
    #[test]
    fn an_ipv4_mapped_address_matches_the_ipv4_rule() {
        let hba = Hba::parse("host all all 127.0.0.1/32 reject").expect("parses");
        assert_eq!(
            hba.method_for(ip("::ffff:127.0.0.1"), "spg", "u", false),
            Some(Method::Reject)
        );
        assert_eq!(
            hba.method_for(ip("::ffff:10.0.0.1"), "spg", "u", false),
            None
        );
    }

    /// A file that will not parse is an ERROR with a line number, never
    /// a silent skip. A typo that reads as "no rule" is how a `reject`
    /// stops rejecting, and the caller turns this into a refusal to
    /// start.
    #[test]
    fn a_malformed_line_names_itself() {
        for (text, want) in [
            ("garbage\n", "line 1"),
            ("host all all 127.0.0.1/32 kerberos\n", "kerberos"),
            ("host all all not-an-address trust\n", "not-an-address"),
            ("host all all\n", "expected 5 fields"),
        ] {
            let err = Hba::parse(text).expect_err(text);
            assert!(err.contains(want), "{text:?}: {err}");
        }
        // Comments and blank lines are not malformed.
        assert!(
            Hba::parse("# just a comment\n\n")
                .expect("parses")
                .is_empty()
        );
    }

    /// A comma list names each database and user in it, and `addr mask`
    /// is the network `addr/len` is, as PostgreSQL reads them.
    #[test]
    fn lists_and_masks_read_as_postgres_reads_them() {
        let hba = Hba::parse(
            "host app,reports alice,bob 10.0.0.0 255.0.0.0 trust\n\
             host all all all reject\n",
        )
        .expect("parses");
        let at = |db: &str, user: &str, peer: &str| hba.method_for(ip(peer), db, user, false);
        assert_eq!(at("app", "alice", "10.1.2.3"), Some(Method::Trust));
        assert_eq!(at("reports", "bob", "10.1.2.3"), Some(Method::Trust));
        assert_eq!(at("app,reports", "alice", "10.1.2.3"), Some(Method::Reject));
        assert_eq!(at("app", "carol", "10.1.2.3"), Some(Method::Reject));
        assert_eq!(at("app", "alice", "11.1.2.3"), Some(Method::Reject));
        assert!(Hba::parse("host all all 10.0.0.0 255.0.255.0 trust\n").is_err());
    }
}
