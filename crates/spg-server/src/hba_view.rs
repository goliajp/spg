//! The rules of `SPG_HBA_FILE` as `pg_hba_file_rules` shows them: the
//! netmask a prefix length spells, `all` as written, and the method by
//! PostgreSQL's name.

use std::net::IpAddr;

use crate::hba::{ConnType, Method};

fn netmask(ip: IpAddr, bits: u8) -> IpAddr {
    match ip {
        IpAddr::V4(_) => IpAddr::from(
            u32::MAX
                .checked_shl(32 - u32::from(bits))
                .unwrap_or(0)
                .to_be_bytes(),
        ),
        IpAddr::V6(_) => IpAddr::from(
            u128::MAX
                .checked_shl(128 - u32::from(bits))
                .unwrap_or(0)
                .to_be_bytes(),
        ),
    }
}

pub(crate) fn file() -> spg_engine::HbaFile {
    let Some(path) = std::env::var(crate::HBA_FILE_ENV)
        .ok()
        .filter(|p| !p.trim().is_empty())
    else {
        return spg_engine::HbaFile::default();
    };
    let file_name = std::path::absolute(&path).map_or(path, |p| p.display().to_string());
    let rules = crate::hba_rules()
        .rules()
        .iter()
        .map(|r| {
            let (address, mask) = match r.net {
                _ if r.all => (Some(String::from("all")), None),
                Some((ip, bits)) => (Some(ip.to_string()), Some(netmask(ip, bits).to_string())),
                None => (None, None),
            };
            spg_engine::HbaRule {
                line_number: i32::try_from(r.line).unwrap_or(i32::MAX),
                conn_type: String::from(match r.conn {
                    ConnType::Local => "local",
                    ConnType::Host => "host",
                    ConnType::HostSsl => "hostssl",
                    ConnType::HostNoSsl => "hostnossl",
                }),
                databases: r.databases.clone(),
                users: r.users.clone(),
                address,
                netmask: mask,
                auth_method: String::from(match r.method {
                    Method::Trust => "trust",
                    Method::Reject => "reject",
                    Method::Scram => "scram-sha-256",
                    Method::Password => "password",
                }),
            }
        })
        .collect();
    spg_engine::HbaFile { file_name, rules }
}
