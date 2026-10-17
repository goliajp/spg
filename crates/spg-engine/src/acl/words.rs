//! The privilege words and letters, and an aclitem's text.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{AclItem, priv_bits};

/// The privilege letters PG renders an aclitem with, in its order (`arwdDxtXUCTcsAm`).
pub(super) const PRIV_LETTERS: [(u16, char); 15] = [
    (priv_bits::INSERT, 'a'),
    (priv_bits::SELECT, 'r'),
    (priv_bits::UPDATE, 'w'),
    (priv_bits::DELETE, 'd'),
    (priv_bits::TRUNCATE, 'D'),
    (priv_bits::REFERENCES, 'x'),
    (priv_bits::TRIGGER, 't'),
    // the non-table privileges, in PG's order: `rwU`, `UC`, `CTc`
    (priv_bits::EXECUTE, 'X'),
    (priv_bits::USAGE, 'U'),
    (priv_bits::CREATE, 'C'),
    (priv_bits::TEMPORARY, 'T'),
    (priv_bits::CONNECT, 'c'),
    (priv_bits::SET, 's'),
    (priv_bits::ALTER_SYSTEM, 'A'),
    (priv_bits::MAINTAIN, 'm'),
];

/// The privilege word → bit. `None` for a word PG would reject.
pub(crate) fn priv_from_word(w: &str) -> Option<u16> {
    // has_table_privilege takes a trailing " WITH GRANT OPTION" on any word
    let bare = w
        .trim()
        .split_once(" WITH ")
        .map_or(w.trim(), |(a, _)| a.trim());
    Some(match bare.to_ascii_uppercase().as_str() {
        "SELECT" => priv_bits::SELECT,
        "INSERT" => priv_bits::INSERT,
        "UPDATE" => priv_bits::UPDATE,
        "DELETE" => priv_bits::DELETE,
        "TRUNCATE" => priv_bits::TRUNCATE,
        "REFERENCES" => priv_bits::REFERENCES,
        "TRIGGER" => priv_bits::TRIGGER,
        "MAINTAIN" => priv_bits::MAINTAIN,
        "USAGE" => priv_bits::USAGE,
        "CREATE" => priv_bits::CREATE,
        "CONNECT" => priv_bits::CONNECT,
        "TEMPORARY" | "TEMP" => priv_bits::TEMPORARY,
        "EXECUTE" => priv_bits::EXECUTE,
        "SET" => priv_bits::SET,
        "ALTER SYSTEM" => priv_bits::ALTER_SYSTEM,
        _ => return None,
    })
}

/// The `privilege_type` word for a single bit — `information_schema` spells
/// these out in full.
pub(crate) fn priv_word(bit: u16) -> &'static str {
    match bit {
        priv_bits::SELECT => "SELECT",
        priv_bits::INSERT => "INSERT",
        priv_bits::UPDATE => "UPDATE",
        priv_bits::DELETE => "DELETE",
        priv_bits::TRUNCATE => "TRUNCATE",
        priv_bits::REFERENCES => "REFERENCES",
        priv_bits::TRIGGER => "TRIGGER",
        priv_bits::MAINTAIN => "MAINTAIN",
        priv_bits::USAGE => "USAGE",
        priv_bits::CREATE => "CREATE",
        priv_bits::CONNECT => "CONNECT",
        priv_bits::TEMPORARY => "TEMPORARY",
        priv_bits::EXECUTE => "EXECUTE",
        priv_bits::SET => "SET",
        priv_bits::ALTER_SYSTEM => "ALTER SYSTEM",
        _ => "",
    }
}

/// Iterate the set bits of a mask in PG's rendering order.
pub(crate) fn priv_iter(mask: u16) -> impl Iterator<Item = u16> {
    PRIV_LETTERS
        .into_iter()
        .filter(move |(bit, _)| mask & *bit != 0)
        .map(|(bit, _)| bit)
}

/// One aclitem's text: `grantee=privs/grantor`, with `*` marking a privilege
/// that carries WITH GRANT OPTION. An empty grantee is PUBLIC (`=r/owner`).
fn render_aclitem(a: &AclItem) -> String {
    let mut s = a.grantee.clone();
    s.push('=');
    for (bit, letter) in PRIV_LETTERS {
        if a.privs & bit != 0 {
            s.push(letter);
            if a.grantable & bit != 0 {
                s.push('*');
            }
        }
    }
    s.push('/');
    s.push_str(&a.grantor);
    s
}

/// An aclitem array as PG prints it, or `None` (SQL NULL) when it is empty —
/// `pg_class.relacl` for a table, `pg_attribute.attacl` for a column.
pub(crate) fn render_acl_list(acl: &[AclItem]) -> Option<String> {
    if acl.is_empty() {
        return None;
    }
    let items: Vec<String> = acl.iter().map(render_aclitem).collect();
    Some(alloc::format!("{{{}}}", items.join(",")))
}
