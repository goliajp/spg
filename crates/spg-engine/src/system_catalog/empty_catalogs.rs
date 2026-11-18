//! The pg_catalog relations SPG lists as empty.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row};

const NDISTINCT: DataType = DataType::TextTyped(spg_storage::TextKind::PgNdistinct);
const DEPENDENCIES: DataType = DataType::TextTyped(spg_storage::TextKind::PgDependencies);
const MCV_LIST: DataType = DataType::TextTyped(spg_storage::TextKind::PgMcvList);
/// PG 18's catalogs for features SPG lacks by design (FDWs, security labels,
/// prepared transactions, shared memory, config files), listed empty: a tool
/// reads that there are none, where a missing catalog stops it. PG's types.
const EMPTY_PG_CATALOGS: &[(&str, &[(&str, DataType)])] = &[
    (
        "pg_event_trigger",
        &[
            ("oid", DataType::Oid),
            ("evtname", DataType::Name),
            ("evtevent", DataType::Name),
            ("evtowner", DataType::Oid),
            ("evtfoid", DataType::Oid),
            ("evtenabled", DataType::Char1),
            ("evttags", DataType::TextArray),
        ],
    ),
    (
        "pg_file_settings",
        &[
            ("sourcefile", DataType::Text),
            ("sourceline", DataType::Int),
            ("seqno", DataType::Int),
            ("name", DataType::Text),
            ("setting", DataType::Text),
            ("applied", DataType::Bool),
            ("error", DataType::Text),
        ],
    ),
    (
        "pg_foreign_data_wrapper",
        &[
            ("oid", DataType::Oid),
            ("fdwname", DataType::Name),
            ("fdwowner", DataType::Oid),
            ("fdwhandler", DataType::Oid),
            ("fdwvalidator", DataType::Oid),
            ("fdwacl", DataType::AclItemArray),
            ("fdwoptions", DataType::TextArray),
        ],
    ),
    (
        "pg_foreign_server",
        &[
            ("oid", DataType::Oid),
            ("srvname", DataType::Name),
            ("srvowner", DataType::Oid),
            ("srvfdw", DataType::Oid),
            ("srvtype", DataType::Text),
            ("srvversion", DataType::Text),
            ("srvacl", DataType::AclItemArray),
            ("srvoptions", DataType::TextArray),
        ],
    ),
    (
        "pg_hba_file_rules",
        &[
            ("rule_number", DataType::Int),
            ("file_name", DataType::Text),
            ("line_number", DataType::Int),
            ("type", DataType::Text),
            ("database", DataType::TextArray),
            ("user_name", DataType::TextArray),
            ("address", DataType::Text),
            ("netmask", DataType::Text),
            ("auth_method", DataType::Text),
            ("options", DataType::TextArray),
            ("error", DataType::Text),
        ],
    ),
    (
        "pg_ident_file_mappings",
        &[
            ("map_number", DataType::Int),
            ("file_name", DataType::Text),
            ("line_number", DataType::Int),
            ("map_name", DataType::Text),
            ("sys_name", DataType::Text),
            ("pg_username", DataType::Text),
            ("error", DataType::Text),
        ],
    ),
    // Its shape; the rows are `pg_namespace::synth_pg_init_privs`'s.
    (
        "pg_init_privs",
        &[
            ("objoid", DataType::Oid),
            ("classoid", DataType::Oid),
            ("objsubid", DataType::Int),
            ("privtype", DataType::Char1),
            ("initprivs", DataType::AclItemArray),
        ],
    ),
    (
        "pg_parameter_acl",
        &[
            ("oid", DataType::Oid),
            ("parname", DataType::Text),
            ("paracl", DataType::AclItemArray),
        ],
    ),
    (
        "pg_prepared_xacts",
        &[
            ("transaction", DataType::Xid),
            ("gid", DataType::Text),
            ("prepared", DataType::Timestamptz),
            ("owner", DataType::Name),
            ("database", DataType::Name),
        ],
    ),
    (
        "pg_publication_namespace",
        &[
            ("oid", DataType::Oid),
            ("pnpubid", DataType::Oid),
            ("pnnspid", DataType::Oid),
        ],
    ),
    (
        "pg_publication_rel",
        &[
            ("oid", DataType::Oid),
            ("prpubid", DataType::Oid),
            ("prrelid", DataType::Oid),
            ("prqual", DataType::PgNodeTree),
            ("prattrs", DataType::Int2Vector),
        ],
    ),
    (
        "pg_publication_tables",
        &[
            ("pubname", DataType::Name),
            ("schemaname", DataType::Name),
            ("tablename", DataType::Name),
            (
                "attnames",
                DataType::ElemArray(spg_storage::ArrayElem::Name),
            ),
            ("rowfilter", DataType::Text),
        ],
    ),
    (
        "pg_replication_origin",
        &[("roident", DataType::Oid), ("roname", DataType::Text)],
    ),
    (
        "pg_replication_origin_status",
        &[
            ("local_id", DataType::Oid),
            ("external_id", DataType::Text),
            ("remote_lsn", DataType::PgLsn),
            ("local_lsn", DataType::PgLsn),
        ],
    ),
    (
        "pg_seclabel",
        &[
            ("objoid", DataType::Oid),
            ("classoid", DataType::Oid),
            ("objsubid", DataType::Int),
            ("provider", DataType::Text),
            ("label", DataType::Text),
        ],
    ),
    (
        "pg_seclabels",
        &[
            ("objoid", DataType::Oid),
            ("classoid", DataType::Oid),
            ("objsubid", DataType::Int),
            ("objtype", DataType::Text),
            ("objnamespace", DataType::Oid),
            ("objname", DataType::Text),
            ("provider", DataType::Text),
            ("label", DataType::Text),
        ],
    ),
    (
        "pg_shdepend",
        &[
            ("dbid", DataType::Oid),
            ("classid", DataType::Oid),
            ("objid", DataType::Oid),
            ("objsubid", DataType::Int),
            ("refclassid", DataType::Oid),
            ("refobjid", DataType::Oid),
            ("deptype", DataType::Char1),
        ],
    ),
    (
        "pg_shdescription",
        &[
            ("objoid", DataType::Oid),
            ("classoid", DataType::Oid),
            ("description", DataType::Text),
        ],
    ),
    (
        "pg_shmem_allocations",
        &[
            ("name", DataType::Text),
            ("off", DataType::BigInt),
            ("size", DataType::BigInt),
            ("allocated_size", DataType::BigInt),
        ],
    ),
    (
        "pg_shmem_allocations_numa",
        &[
            ("name", DataType::Text),
            ("numa_node", DataType::Int),
            ("size", DataType::BigInt),
        ],
    ),
    (
        "pg_shseclabel",
        &[
            ("objoid", DataType::Oid),
            ("classoid", DataType::Oid),
            ("provider", DataType::Text),
            ("label", DataType::Text),
        ],
    ),
    (
        "pg_statistic_ext_data",
        &[
            ("stxoid", DataType::Oid),
            ("stxdinherit", DataType::Bool),
            ("stxdndistinct", NDISTINCT),
            ("stxddependencies", DEPENDENCIES),
            ("stxdmcv", MCV_LIST),
            ("stxdexpr", DataType::TextArray),
        ],
    ),
    (
        "pg_stats_ext",
        &[
            ("schemaname", DataType::Name),
            ("tablename", DataType::Name),
            ("statistics_schemaname", DataType::Name),
            ("statistics_name", DataType::Name),
            ("statistics_owner", DataType::Name),
            (
                "attnames",
                DataType::ElemArray(spg_storage::ArrayElem::Name),
            ),
            ("exprs", DataType::TextArray),
            ("kinds", DataType::Char1Array),
            ("inherited", DataType::Bool),
            ("n_distinct", NDISTINCT),
            ("dependencies", DEPENDENCIES),
            ("most_common_vals", DataType::TextArray),
            ("most_common_val_nulls", DataType::BoolArray),
            ("most_common_freqs", DataType::FloatArray),
            ("most_common_base_freqs", DataType::FloatArray),
        ],
    ),
    (
        "pg_stats_ext_exprs",
        &[
            ("schemaname", DataType::Name),
            ("tablename", DataType::Name),
            ("statistics_schemaname", DataType::Name),
            ("statistics_name", DataType::Name),
            ("statistics_owner", DataType::Name),
            ("expr", DataType::Text),
            ("inherited", DataType::Bool),
            ("null_frac", DataType::Real),
            ("avg_width", DataType::Int),
            ("n_distinct", DataType::Real),
            ("most_common_vals", DataType::AnyArray),
            ("most_common_freqs", DataType::RealArray),
            ("histogram_bounds", DataType::AnyArray),
            ("correlation", DataType::Real),
            ("most_common_elems", DataType::AnyArray),
            ("most_common_elem_freqs", DataType::RealArray),
            ("elem_count_histogram", DataType::RealArray),
        ],
    ),
    (
        "pg_subscription_rel",
        &[
            ("srsubid", DataType::Oid),
            ("srrelid", DataType::Oid),
            ("srsubstate", DataType::Char1),
            ("srsublsn", DataType::PgLsn),
        ],
    ),
    (
        "pg_transform",
        &[
            ("oid", DataType::Oid),
            ("trftype", DataType::Oid),
            ("trflang", DataType::Oid),
            ("trffromsql", DataType::RegProc),
            ("trftosql", DataType::RegProc),
        ],
    ),
    (
        "pg_user_mapping",
        &[
            ("oid", DataType::Oid),
            ("umuser", DataType::Oid),
            ("umserver", DataType::Oid),
            ("umoptions", DataType::TextArray),
        ],
    ),
    (
        "pg_user_mappings",
        &[
            ("umid", DataType::Oid),
            ("srvid", DataType::Oid),
            ("srvname", DataType::Name),
            ("umuser", DataType::Oid),
            ("usename", DataType::Name),
            ("umoptions", DataType::TextArray),
        ],
    ),
];

/// Look up an empty catalog by its `__spg_pg_`-rewritten name.
pub(crate) fn synth_empty_pg_catalog(view: &str) -> Option<(Vec<ColumnSchema>, Vec<Row<'static>>)> {
    let bare = view.strip_prefix("__spg_pg_")?;
    let (_, cols) = EMPTY_PG_CATALOGS
        .iter()
        .find(|(name, _)| name.strip_prefix("pg_") == Some(bare))?;
    let schema = cols
        .iter()
        .map(|(n, t)| ColumnSchema::new(*n, *t, true))
        .collect();
    Some((schema, Vec::new()))
}
