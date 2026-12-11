//! A session parameter cleared: RESET, SET … TO DEFAULT, and a setting a
//! routine or a statement's SET LOCAL had changed put back to none.

use crate::Engine;

impl Engine {
    /// Clear a session parameter, PG's way.
    ///
    /// v7.39 — a CUSTOM (dotted) parameter that this session has set
    /// once stays defined for the rest of the session and reads back an
    /// EMPTY STRING, not nothing: measured on PG 18.6, `SET app.z='1';
    /// RESET app.z; current_setting('app.z', true)` answers `''`, and so
    /// does the same read after a `SET LOCAL app.y` transaction commits.
    /// A name this session never set still answers NULL, as on PG. A
    /// reset `timezone` goes back to the server's zone.
    pub(crate) fn clear_session_param(&mut self, name: &str) {
        let key = name.to_ascii_lowercase();
        let is_search_path = key == "search_path";
        let is_escapes = key == "standard_conforming_strings";
        if key.contains('.') {
            self.sess_settings_mut()
                .session_params
                .insert(key, alloc::string::String::new());
        } else {
            self.sess_settings_mut().session_params.remove(&key);
            crate::host::seed_server_zone(self.sess_settings_mut());
        }
        self.refresh_render_style();
        if is_search_path {
            self.refresh_search_path();
        }
        // back to PostgreSQL's default `on`: a backslash is a plain character
        if is_escapes && !self.sess().speaks_mysql && self.sess().backslash_escapes {
            self.sess_settings_mut().backslash_escapes = false;
            self.sess_mut().plan_cache.clear();
        }
    }
}
