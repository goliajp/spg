use spg_storage::Catalog;

use crate::Engine;
use crate::role_directory::RoleDirectory;

/// What resolution can see: with no engine, a statement's copy of the roles.
#[derive(Clone, Copy, Default)]
pub(crate) struct RegScope<'a> {
    pub cat: Option<&'a Catalog>,
    pub engine: Option<&'a Engine>,
    pub roles: Option<&'a RoleDirectory>,
}

impl<'a> RegScope<'a> {
    pub(crate) fn of(ctx: &crate::eval::EvalContext<'a>) -> Self {
        Self {
            cat: ctx.catalog,
            engine: ctx.engine,
            roles: ctx.roles,
        }
    }

    pub(super) fn role<T>(self, ask: impl Fn(&RoleDirectory) -> Option<T>) -> Option<T> {
        match self.engine {
            Some(e) => ask(&RoleDirectory::of(e)),
            None => ask(self.roles?),
        }
    }
}
