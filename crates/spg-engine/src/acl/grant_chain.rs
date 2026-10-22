//! A GRANT or REVOKE on one written-out list, as PostgreSQL 18.6 applies
//! it. An entry is what one grantee holds from one grantor. A REVOKE takes
//! a privilege's grant option with it; what the grantee granted on an
//! option it no longer holds from anyone is a dependent privilege, which
//! refuses the REVOKE, or under CASCADE is revoked in turn.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::AclItem;

use crate::EngineError;

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Apply a GRANT or REVOKE of `mask` by `grantor` to a written-out list.
pub(crate) fn edit(
    acl: &mut Vec<AclItem>,
    mask: u16,
    grantees: &[String],
    grant: bool,
    grant_option: bool,
    grantor: &str,
    cascade: bool,
) -> Result<(), EngineError> {
    if mask == 0 {
        return Ok(());
    }
    if grant {
        for g in grantees {
            let at = (acl.iter()).position(|a| same(&a.grantee, g) && same(&a.grantor, grantor));
            match at {
                Some(i) => {
                    acl[i].privs |= mask;
                    if grant_option {
                        acl[i].grantable |= mask;
                    }
                }
                None => acl.push(AclItem {
                    grantee: g.clone(),
                    privs: mask,
                    grantable: if grant_option { mask } else { 0 },
                    grantor: String::from(grantor),
                }),
            }
        }
        return Ok(());
    }
    let mut next = acl.clone();
    let mut dependent = false;
    for g in grantees {
        dependent |= spg_storage::acl_revoke(&mut next, g, grantor, mask, grant_option);
    }
    if dependent && !cascade {
        return Err(EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("2BP01"),
            message: String::from(
                "dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
            ),
        });
    }
    *acl = next;
    Ok(())
}
