//! The parameters PostgreSQL 18.6 compiles with one value and runs with
//! another, worked out at startup: `pg_settings.boot_val` reports the first,
//! `setting` and `reset_val` the second (the catalog's default). The buffer
//! pools follow the default `shared_buffers` of 128MB; `max_stack_depth`
//! follows the platform's stack.

/// The compiled value of `name`, in the parameter's unit as `pg_settings`
/// shows it, where it is not the one it runs with.
pub(crate) fn compiled_in_unit(name: &str) -> Option<&'static str> {
    const COMPILED: &[(&str, &str)] = &[
        ("commit_timestamp_buffers", "0"),
        ("huge_pages_status", "unknown"),
        ("io_max_concurrency", "-1"),
        ("max_stack_depth", "100"),
        ("subtransaction_buffers", "0"),
        ("transaction_buffers", "0"),
        ("wal_buffers", "-1"),
    ];
    COMPILED
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| *v)
}
