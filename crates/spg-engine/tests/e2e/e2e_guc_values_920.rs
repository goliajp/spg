//! 9.2.0 — boolean and enumerated parameters read as PostgreSQL 18.6 reads
//! them: SET takes PostgreSQL's spellings (any case, `t`, `of`, an
//! enumerated value's other names such as `on` for wal_compression's
//! `pglz`) and SHOW, pg_settings and set_config answer the value they stand
//! for; anything else is refused with 22023 and, for an enumerated one, the
//! values it takes. Every enumerated parameter lists its values in
//! pg_settings.enumvals. set_config(…, true) outside a transaction answers
//! the value and keeps nothing; ALTER ROLE … SET checks the value and
//! pg_roles.rolconfig shows it; RESET of a transaction's own settings, the
//! seed and is_superuser is refused, and RESET session_authorization works.
//! SPG stored whatever was written, and SHOW echoed it.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn spellings_read_as_the_value_they_stand_for() {
    check(SPELLINGS);
}

#[test]
fn reset_refuses_what_postgres_refuses() {
    check(RESETS);
}

#[test]
fn set_config_and_role_settings_take_the_same_values() {
    check(SET_CONFIG_AND_ROLES);
}

const SPELLINGS: &[(&str, &str)] = &[
    ("SET backslash_quote = 'SAFE_ENCODING'", "SET"),
    ("SHOW backslash_quote", "safe_encoding"),
    ("SET backslash_quote = 'true'", "SET"),
    ("SHOW backslash_quote", "on"),
    (
        "SET backslash_quote = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"backslash_quote\": \"bogus\"\nHINT:  Available values: safe_encoding, on, off.",
    ),
    ("SHOW backslash_quote", "on"),
    ("RESET backslash_quote", "RESET"),
    ("SET bytea_output = 'ESCAPE'", "SET"),
    ("SHOW bytea_output", "escape"),
    (
        "SET bytea_output = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"bytea_output\": \"bogus\"\nHINT:  Available values: escape, hex.",
    ),
    ("SHOW bytea_output", "escape"),
    ("RESET bytea_output", "RESET"),
    ("SET client_min_messages = 'WARNING'", "SET"),
    ("SHOW client_min_messages", "warning"),
    ("SET client_min_messages = 'info'", "SET"),
    ("SHOW client_min_messages", "info"),
    (
        "SET client_min_messages = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"client_min_messages\": \"bogus\"\nHINT:  Available values: debug5, debug4, debug3, debug2, debug1, log, notice, warning, error.",
    ),
    ("SHOW client_min_messages", "info"),
    ("RESET client_min_messages", "RESET"),
    ("SET compute_query_id = 'AUTO'", "SET"),
    ("SHOW compute_query_id", "auto"),
    ("SET compute_query_id = 'true'", "SET"),
    ("SHOW compute_query_id", "on"),
    (
        "SET compute_query_id = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"compute_query_id\": \"bogus\"\nHINT:  Available values: auto, regress, on, off.",
    ),
    ("SHOW compute_query_id", "on"),
    ("RESET compute_query_id", "RESET"),
    ("SET constraint_exclusion = 'PARTITION'", "SET"),
    ("SHOW constraint_exclusion", "partition"),
    ("SET constraint_exclusion = 'true'", "SET"),
    ("SHOW constraint_exclusion", "on"),
    (
        "SET constraint_exclusion = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"constraint_exclusion\": \"bogus\"\nHINT:  Available values: partition, on, off.",
    ),
    ("SHOW constraint_exclusion", "on"),
    ("RESET constraint_exclusion", "RESET"),
    (
        "SET debug_logical_replication_streaming = 'BUFFERED'",
        "SET",
    ),
    ("SHOW debug_logical_replication_streaming", "buffered"),
    (
        "SET debug_logical_replication_streaming = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"debug_logical_replication_streaming\": \"bogus\"\nHINT:  Available values: buffered, immediate.",
    ),
    ("SHOW debug_logical_replication_streaming", "buffered"),
    ("RESET debug_logical_replication_streaming", "RESET"),
    ("SET debug_parallel_query = 'OFF'", "SET"),
    ("SHOW debug_parallel_query", "off"),
    ("SET debug_parallel_query = 'true'", "SET"),
    ("SHOW debug_parallel_query", "on"),
    (
        "SET debug_parallel_query = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"debug_parallel_query\": \"bogus\"\nHINT:  Available values: off, on, regress.",
    ),
    ("SHOW debug_parallel_query", "on"),
    ("RESET debug_parallel_query", "RESET"),
    ("SET default_toast_compression = 'PGLZ'", "SET"),
    ("SHOW default_toast_compression", "pglz"),
    (
        "SET default_toast_compression = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"default_toast_compression\": \"bogus\"\nHINT:  Available values: pglz, lz4.",
    ),
    ("SHOW default_toast_compression", "pglz"),
    ("RESET default_toast_compression", "RESET"),
    ("SET default_transaction_isolation = 'SERIALIZABLE'", "SET"),
    ("SHOW default_transaction_isolation", "serializable"),
    (
        "SET default_transaction_isolation = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"default_transaction_isolation\": \"bogus\"\nHINT:  Available values: serializable, repeatable read, read committed, read uncommitted.",
    ),
    ("SHOW default_transaction_isolation", "serializable"),
    ("RESET default_transaction_isolation", "RESET"),
    ("SET file_copy_method = 'COPY'", "SET"),
    ("SHOW file_copy_method", "copy"),
    (
        "SET file_copy_method = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"file_copy_method\": \"bogus\"\nHINT:  Available values: copy, clone.",
    ),
    ("SHOW file_copy_method", "copy"),
    ("RESET file_copy_method", "RESET"),
    ("SET icu_validation_level = 'WARNING'", "SET"),
    ("SHOW icu_validation_level", "warning"),
    ("SET icu_validation_level = 'info'", "SET"),
    ("SHOW icu_validation_level", "info"),
    (
        "SET icu_validation_level = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"icu_validation_level\": \"bogus\"\nHINT:  Available values: disabled, debug5, debug4, debug3, debug2, debug1, log, notice, warning, error.",
    ),
    ("SHOW icu_validation_level", "info"),
    ("RESET icu_validation_level", "RESET"),
    ("SET IntervalStyle = 'POSTGRES'", "SET"),
    ("SHOW IntervalStyle", "postgres"),
    (
        "SET IntervalStyle = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"IntervalStyle\": \"bogus\"\nHINT:  Available values: postgres, postgres_verbose, sql_standard, iso_8601.",
    ),
    ("SHOW IntervalStyle", "postgres"),
    ("RESET IntervalStyle", "RESET"),
    ("SET log_error_verbosity = 'TERSE'", "SET"),
    ("SHOW log_error_verbosity", "terse"),
    (
        "SET log_error_verbosity = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"log_error_verbosity\": \"bogus\"\nHINT:  Available values: terse, default, verbose.",
    ),
    ("SHOW log_error_verbosity", "terse"),
    ("RESET log_error_verbosity", "RESET"),
    ("SET log_min_error_statement = 'WARNING'", "SET"),
    ("SHOW log_min_error_statement", "warning"),
    ("SET log_min_error_statement = 'debug'", "SET"),
    ("SHOW log_min_error_statement", "debug2"),
    (
        "SET log_min_error_statement = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"log_min_error_statement\": \"bogus\"\nHINT:  Available values: debug5, debug4, debug3, debug2, debug1, info, notice, warning, error, log, fatal, panic.",
    ),
    ("SHOW log_min_error_statement", "debug2"),
    ("RESET log_min_error_statement", "RESET"),
    ("SET log_min_messages = 'WARNING'", "SET"),
    ("SHOW log_min_messages", "warning"),
    ("SET log_min_messages = 'debug'", "SET"),
    ("SHOW log_min_messages", "debug2"),
    (
        "SET log_min_messages = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"log_min_messages\": \"bogus\"\nHINT:  Available values: debug5, debug4, debug3, debug2, debug1, info, notice, warning, error, log, fatal, panic.",
    ),
    ("SHOW log_min_messages", "debug2"),
    ("RESET log_min_messages", "RESET"),
    ("SET log_statement = 'NONE'", "SET"),
    ("SHOW log_statement", "none"),
    (
        "SET log_statement = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"log_statement\": \"bogus\"\nHINT:  Available values: none, ddl, mod, all.",
    ),
    ("SHOW log_statement", "none"),
    ("RESET log_statement", "RESET"),
    ("SET password_encryption = 'MD5'", "SET"),
    ("SHOW password_encryption", "md5"),
    (
        "SET password_encryption = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"password_encryption\": \"bogus\"\nHINT:  Available values: md5, scram-sha-256.",
    ),
    ("SHOW password_encryption", "md5"),
    ("RESET password_encryption", "RESET"),
    ("SET plan_cache_mode = 'AUTO'", "SET"),
    ("SHOW plan_cache_mode", "auto"),
    (
        "SET plan_cache_mode = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"plan_cache_mode\": \"bogus\"\nHINT:  Available values: auto, force_generic_plan, force_custom_plan.",
    ),
    ("SHOW plan_cache_mode", "auto"),
    ("RESET plan_cache_mode", "RESET"),
    ("SET session_replication_role = 'ORIGIN'", "SET"),
    ("SHOW session_replication_role", "origin"),
    (
        "SET session_replication_role = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"session_replication_role\": \"bogus\"\nHINT:  Available values: origin, replica, local.",
    ),
    ("SHOW session_replication_role", "origin"),
    ("RESET session_replication_role", "RESET"),
    ("SET stats_fetch_consistency = 'NONE'", "SET"),
    ("SHOW stats_fetch_consistency", "none"),
    (
        "SET stats_fetch_consistency = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"stats_fetch_consistency\": \"bogus\"\nHINT:  Available values: none, cache, snapshot.",
    ),
    ("SHOW stats_fetch_consistency", "none"),
    ("RESET stats_fetch_consistency", "RESET"),
    ("SET synchronous_commit = 'LOCAL'", "SET"),
    ("SHOW synchronous_commit", "local"),
    ("SET synchronous_commit = 'true'", "SET"),
    ("SHOW synchronous_commit", "on"),
    (
        "SET synchronous_commit = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"synchronous_commit\": \"bogus\"\nHINT:  Available values: local, remote_write, remote_apply, on, off.",
    ),
    ("SHOW synchronous_commit", "on"),
    ("RESET synchronous_commit", "RESET"),
    ("SET track_functions = 'NONE'", "SET"),
    ("SHOW track_functions", "none"),
    (
        "SET track_functions = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"track_functions\": \"bogus\"\nHINT:  Available values: none, pl, all.",
    ),
    ("SHOW track_functions", "none"),
    ("RESET track_functions", "RESET"),
    ("SET transaction_isolation = 'SERIALIZABLE'", "SET"),
    ("SHOW transaction_isolation", "read committed"),
    ("SET transaction_isolation = 'serializable'", "SET"),
    ("SHOW transaction_isolation", "read committed"),
    (
        "SET transaction_isolation = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"transaction_isolation\": \"bogus\"\nHINT:  Available values: serializable, repeatable read, read committed, read uncommitted.",
    ),
    ("SHOW transaction_isolation", "read committed"),
    (
        "RESET transaction_isolation",
        "ERROR:  0A000: parameter \"transaction_isolation\" cannot be reset",
    ),
    ("SET wal_compression = 'PGLZ'", "SET"),
    ("SHOW wal_compression", "pglz"),
    ("SET wal_compression = 'on'", "SET"),
    ("SHOW wal_compression", "pglz"),
    (
        "SET wal_compression = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"wal_compression\": \"bogus\"\nHINT:  Available values: pglz, lz4, zstd, on, off.",
    ),
    ("SHOW wal_compression", "pglz"),
    ("RESET wal_compression", "RESET"),
    ("SET xmlbinary = 'BASE64'", "SET"),
    ("SHOW xmlbinary", "base64"),
    (
        "SET xmlbinary = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"xmlbinary\": \"bogus\"\nHINT:  Available values: base64, hex.",
    ),
    ("SHOW xmlbinary", "base64"),
    ("RESET xmlbinary", "RESET"),
    ("SET xmloption = 'CONTENT'", "SET"),
    ("SHOW xmloption", "content"),
    (
        "SET xmloption = 'bogus'",
        "ERROR:  22023: invalid value for parameter \"xmloption\": \"bogus\"\nHINT:  Available values: content, document.",
    ),
    ("SHOW xmloption", "content"),
    ("RESET xmloption", "RESET"),
    ("SET wal_compression = 'on'", "SET"),
    ("SHOW wal_compression", "pglz"),
    ("SET enable_seqscan = 'true'", "SET"),
    ("SHOW enable_seqscan", "on"),
    ("SET enable_seqscan = 'FALSE'", "SET"),
    ("SHOW enable_seqscan", "off"),
    ("SET enable_seqscan = 'Yes'", "SET"),
    ("SHOW enable_seqscan", "on"),
    ("SET enable_seqscan = 'n'", "SET"),
    ("SHOW enable_seqscan", "off"),
    ("SET enable_seqscan = 't'", "SET"),
    ("SHOW enable_seqscan", "on"),
    ("SET enable_seqscan = 'tr'", "SET"),
    ("SHOW enable_seqscan", "on"),
    ("SET enable_seqscan = 'of'", "SET"),
    ("SHOW enable_seqscan", "off"),
    (
        "SET enable_seqscan = 'o'",
        "ERROR:  22023: parameter \"enable_seqscan\" requires a Boolean value",
    ),
    ("SHOW enable_seqscan", "off"),
    (
        "SET enable_seqscan = '2'",
        "ERROR:  22023: parameter \"enable_seqscan\" requires a Boolean value",
    ),
    ("SHOW enable_seqscan", "off"),
    (
        "SET enable_seqscan = '  on'",
        "ERROR:  22023: parameter \"enable_seqscan\" requires a Boolean value",
    ),
    ("SHOW enable_seqscan", "off"),
    ("SET enable_seqscan = '1'", "SET"),
    ("SHOW enable_seqscan", "on"),
    ("SET enable_seqscan = '0'", "SET"),
    ("SHOW enable_seqscan", "off"),
    ("RESET enable_seqscan", "RESET"),
];
const RESETS: &[(&str, &str)] = &[
    (
        "RESET transaction_isolation",
        "ERROR:  0A000: parameter \"transaction_isolation\" cannot be reset",
    ),
    (
        "RESET transaction_read_only",
        "ERROR:  0A000: parameter \"transaction_read_only\" cannot be reset",
    ),
    (
        "RESET transaction_deferrable",
        "ERROR:  0A000: parameter \"transaction_deferrable\" cannot be reset",
    ),
    ("RESET session_authorization", "RESET"),
    ("RESET role", "RESET"),
    ("RESET all", "RESET"),
    (
        "RESET is_superuser",
        "ERROR:  55P02: parameter \"is_superuser\" cannot be changed",
    ),
    (
        "RESET server_version",
        "ERROR:  55P02: parameter \"server_version\" cannot be changed",
    ),
    (
        "RESET seed",
        "ERROR:  0A000: parameter \"seed\" cannot be reset",
    ),
    ("RESET timezone", "RESET"),
    (
        "RESET nosuch",
        "ERROR:  42704: unrecognized configuration parameter \"nosuch\"",
    ),
    (
        "RESET wal_level",
        "ERROR:  55P02: parameter \"wal_level\" cannot be changed without restarting the server",
    ),
];
const SET_CONFIG_AND_ROLES: &[(&str, &str)] = &[
    (
        "SELECT name, enumvals FROM pg_settings WHERE vartype = 'enum' ORDER BY name COLLATE \"C\"",
        "IntervalStyle|{postgres,postgres_verbose,sql_standard,iso_8601}\narchive_mode|{always,on,off}\nbackslash_quote|{safe_encoding,on,off}\nbytea_output|{escape,hex}\nclient_min_messages|{debug5,debug4,debug3,debug2,debug1,log,notice,warning,error}\ncompute_query_id|{auto,regress,on,off}\nconstraint_exclusion|{partition,on,off}\ndebug_logical_replication_streaming|{buffered,immediate}\ndebug_parallel_query|{off,on,regress}\ndefault_toast_compression|{pglz,lz4}\ndefault_transaction_isolation|{serializable,\"repeatable read\",\"read committed\",\"read uncommitted\"}\ndynamic_shared_memory_type|{posix,sysv,mmap}\nfile_copy_method|{copy,clone}\nfile_extend_method|{posix_fallocate,write_zeros}\nhuge_pages|{off,on,try}\nhuge_pages_status|{off,on,unknown}\nicu_validation_level|{disabled,debug5,debug4,debug3,debug2,debug1,log,notice,warning,error}\nio_method|{sync,worker,io_uring}\nlog_error_verbosity|{terse,default,verbose}\nlog_min_error_statement|{debug5,debug4,debug3,debug2,debug1,info,notice,warning,error,log,fatal,panic}\nlog_min_messages|{debug5,debug4,debug3,debug2,debug1,info,notice,warning,error,log,fatal,panic}\nlog_statement|{none,ddl,mod,all}\npassword_encryption|{md5,scram-sha-256}\nplan_cache_mode|{auto,force_generic_plan,force_custom_plan}\nrecovery_init_sync_method|{fsync,syncfs}\nrecovery_prefetch|{off,on,try}\nrecovery_target_action|{pause,promote,shutdown}\nsession_replication_role|{origin,replica,local}\nshared_memory_type|{sysv,mmap}\nssl_max_protocol_version|{\"\",TLSv1,TLSv1.1,TLSv1.2,TLSv1.3}\nssl_min_protocol_version|{TLSv1,TLSv1.1,TLSv1.2,TLSv1.3}\nstats_fetch_consistency|{none,cache,snapshot}\nsynchronous_commit|{local,remote_write,remote_apply,on,off}\nsyslog_facility|{local0,local1,local2,local3,local4,local5,local6,local7}\ntrack_functions|{none,pl,all}\ntransaction_isolation|{serializable,\"repeatable read\",\"read committed\",\"read uncommitted\"}\nwal_compression|{pglz,lz4,zstd,on,off}\nwal_level|{minimal,replica,logical}\nwal_sync_method|{fsync,fdatasync,open_sync,open_datasync}\nxmlbinary|{base64,hex}\nxmloption|{content,document}",
    ),
    (
        "SELECT count(*) FROM pg_settings WHERE vartype = 'enum' AND enumvals IS NULL",
        "0",
    ),
    ("SELECT set_config('enable_seqscan', 'no', true)", "off"),
    ("SHOW enable_seqscan", "on"),
    ("SELECT set_config('work_mem', '8MB', true)", "8MB"),
    ("SHOW work_mem", "4MB"),
    (
        "SELECT set_config('client_min_messages', 'WARNING', true)",
        "warning",
    ),
    ("SHOW client_min_messages", "notice"),
    ("BEGIN", "BEGIN"),
    ("SELECT set_config('enable_seqscan', 'no', true)", "off"),
    ("SHOW enable_seqscan", "off"),
    ("COMMIT", "COMMIT"),
    ("SHOW enable_seqscan", "on"),
    ("SELECT set_config('enable_seqscan', 'yes', false)", "on"),
    (
        "SELECT set_config('enable_seqscan', 'bogus', false)",
        "ERROR:  22023: parameter \"enable_seqscan\" requires a Boolean value",
    ),
    (
        "SELECT set_config('IntervalStyle', 'SQL_standard', false)",
        "sql_standard",
    ),
    ("SHOW IntervalStyle", "sql_standard"),
    (
        "SELECT name, setting FROM pg_settings WHERE name IN ('enable_seqscan', 'IntervalStyle', 'client_min_messages') ORDER BY name COLLATE \"C\"",
        "IntervalStyle|sql_standard\nclient_min_messages|notice\nenable_seqscan|on",
    ),
    ("SET client_min_messages TO WARNING", "SET"),
    ("SELECT current_setting('client_min_messages')", "warning"),
    (
        "ALTER ROLE postgres SET enable_seqscan = 'no'",
        "ALTER ROLE",
    ),
    (
        "SELECT rolconfig FROM pg_roles WHERE rolname = 'postgres'",
        "{enable_seqscan=no}",
    ),
    (
        "ALTER ROLE postgres SET enable_seqscan = 'bogus'",
        "ERROR:  22023: parameter \"enable_seqscan\" requires a Boolean value",
    ),
    ("ALTER ROLE postgres RESET enable_seqscan", "ALTER ROLE"),
];
