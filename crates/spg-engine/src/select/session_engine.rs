use alloc::string::String;

use crate::Engine;

/// Whether the view `v` a CTE was expanded from has a body a release before
/// 9.2.0 stored, or is not found (see `ViewDef::older_release`).
pub(crate) fn older_view(cat: &spg_storage::Catalog, v: &str) -> bool {
    let def = cat.view(v).or_else(|| cat.view_written(v, true));
    def.is_none_or(|d| d.older_release)
}

/// While the value answered lives, the body of the view `v` a CTE was
/// expanded from runs as its release stored it: one this release stored
/// resolves its names as a client's.
pub(super) fn running_view(cat: &spg_storage::Catalog, v: Option<&str>) -> Option<impl Sized> {
    v.map(|v| crate::replay_mode::running_stored(older_view(cat, v)))
}

impl Engine {
    /// An engine over `catalog` that answers as this session: its clock and salt, its
    /// parameters (where the session user, the role in effect, the time zone and every `SET`
    /// live), its names (a part run on it installs them), the role store, the dialect, the
    /// rendering settings and the zone database, what it sees of other transactions and the
    /// locks; what a part raises is the statement's.
    pub(super) fn session_engine(&self, catalog: crate::Catalog) -> Engine {
        let mut e = Engine::on_live(catalog);
        e.eval_notices = alloc::sync::Arc::clone(&self.eval_notices);
        e.select_reads.clone_from(&self.select_reads);
        e.booked_sleep_us = alloc::sync::Arc::clone(&self.booked_sleep_us);
        e.shared = alloc::sync::Arc::clone(&self.shared);
        e.part_of = Some(self.as_whole());
        e.rel_lock_waiting = alloc::sync::Arc::clone(&self.rel_lock_waiting);
        e.stmt_table_wants = alloc::sync::Arc::clone(&self.stmt_table_wants);
        if let Some(c) = self.clock {
            e = e.with_clock(c);
        }
        if let Some(f) = self.salt_fn {
            e = e.with_salt_fn(f);
        }
        let (from, to) = (self.sess(), e.sess_mut());
        (to.names, to.path_role) = (from.names.clone(), from.path_role.clone());
        to.type_path = from.type_path.copy();
        to.session_params.clone_from(&from.session_params);
        to.backslash_escapes = from.backslash_escapes;
        to.speaks_mysql = from.speaks_mysql;
        to.mysql_strict = from.mysql_strict;
        to.render_style = from.render_style;
        // what an event trigger's function asks about its command
        to.watched_commands.clone_from(&from.watched_commands);
        e.world.users.clone_from(&self.world.users);
        e.tz_offset_fn = self.tz_offset_fn;
        e.tz_localize_fn = self.tz_localize_fn;
        e.tz_abbrev_fn = self.tz_abbrev_fn;
        e
    }

    /// A view's body reads as the view's owner, as PostgreSQL reads it,
    /// unless the view reads as its reader.
    pub(super) fn read_as_view_owner(&self, e: &mut Engine, view: Option<&str>) {
        if let Some(v) = view
            && !self.view_is_security_invoker(v)
        {
            let key = String::from(crate::session::VIEW_OWNER_KEY);
            e.sess_mut().session_params.insert(key, self.view_owner(v));
        }
    }
}
