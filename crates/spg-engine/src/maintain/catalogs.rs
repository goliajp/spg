// CODEGEN: PostgreSQL 18.6's system tables as a database-wide VACUUM or ANALYZE visits them
//! The system tables a database-wide VACUUM or ANALYZE visits before the
//! user's, in the order PostgreSQL 18.6's `pg_class` holds them; a role
//! that may maintain none of them is warned of each, as PostgreSQL warns.

use crate::Engine;

const SYSTEM_TABLES: [&str; 68] = [
    "pg_statistic",
    "pg_type",
    "pg_attrdef",
    "pg_inherits",
    "pg_index",
    "pg_operator",
    "pg_opfamily",
    "pg_opclass",
    "pg_am",
    "pg_amop",
    "pg_amproc",
    "pg_foreign_table",
    "pg_language",
    "pg_largeobject_metadata",
    "pg_aggregate",
    "pg_statistic_ext",
    "pg_rewrite",
    "pg_trigger",
    "pg_authid",
    "pg_event_trigger",
    "pg_description",
    "pg_largeobject",
    "pg_ts_config",
    "pg_statistic_ext_data",
    "pg_cast",
    "pg_enum",
    "pg_namespace",
    "pg_conversion",
    "pg_depend",
    "pg_database",
    "pg_db_role_setting",
    "sql_features",
    "sql_implementation_info",
    "pg_constraint",
    "pg_user_mapping",
    "sql_parts",
    "sql_sizing",
    "pg_subscription",
    "pg_attribute",
    "pg_proc",
    "pg_class",
    "pg_init_privs",
    "pg_seclabel",
    "pg_shseclabel",
    "pg_collation",
    "pg_parameter_acl",
    "pg_tablespace",
    "pg_auth_members",
    "pg_shdepend",
    "pg_shdescription",
    "pg_ts_config_map",
    "pg_ts_dict",
    "pg_ts_parser",
    "pg_ts_template",
    "pg_extension",
    "pg_foreign_data_wrapper",
    "pg_foreign_server",
    "pg_policy",
    "pg_replication_origin",
    "pg_default_acl",
    "pg_partitioned_table",
    "pg_range",
    "pg_transform",
    "pg_sequence",
    "pg_publication",
    "pg_publication_namespace",
    "pg_publication_rel",
    "pg_subscription_rel",
];

impl Engine {
    /// A warning for each system table, unless the role may maintain them:
    /// a superuser, or a member of `pg_maintain`.
    pub(crate) fn warn_system_tables(&mut self, verb: &str) {
        let roles = self.world.users.effective_roles(self.current_role());
        let maintains =
            crate::predefined_roles::table_privs(&roles) & spg_storage::priv_bits::MAINTAIN != 0;
        if self.is_superuser() || maintains {
            return;
        }
        for name in SYSTEM_TABLES {
            self.warning(alloc::format!(
                "permission denied to {verb} \"{name}\", skipping it"
            ));
        }
    }
}
