// CODEGEN: PostgreSQL 18.6's pg_class and pg_attribute rows for these views
//! The columns of each view, as PostgreSQL 18.6 defines them.

/// `(view, PostgreSQL's oid, "column:type,…")`, as 18.6 defines them.
pub(crate) const SHAPES: &[(&str, i64, &str)] = &[
    (
        "pg_aios",
        12355,
        "pid:integer,io_id:integer,io_generation:bigint,state:text,operation:text,off:bigint,length:bigint,target:text,handle_data_len:smallint,raw_result:integer,result:text,target_desc:text,f_sync:boolean,f_localmem:boolean,f_buffered:boolean",
    ),
    (
        "pg_available_extension_versions",
        12085,
        "name:name,version:text,installed:boolean,superuser:boolean,trusted:boolean,relocatable:boolean,schema:name,requires:name[],comment:text",
    ),
    (
        "pg_available_extensions",
        12081,
        "name:name,default_version:text,installed_version:text,comment:text",
    ),
    (
        "pg_backend_memory_contexts",
        12142,
        "name:text,ident:text,type:text,level:integer,path:integer[],total_bytes:bigint,total_nblocks:bigint,free_bytes:bigint,free_chunks:bigint,used_bytes:bigint",
    ),
    ("pg_config", 12130, "name:text,setting:text"),
    (
        "pg_cursors",
        12077,
        "name:text,statement:text,is_holdable:boolean,is_binary:boolean,is_scrollable:boolean,creation_time:timestamp with time zone",
    ),
    (
        "pg_stat_all_indexes",
        12187,
        "relid:oid,indexrelid:oid,schemaname:name,relname:name,indexrelname:name,idx_scan:bigint,last_idx_scan:timestamp with time zone,idx_tup_read:bigint,idx_tup_fetch:bigint",
    ),
    (
        "pg_stat_all_tables",
        12146,
        "relid:oid,schemaname:name,relname:name,seq_scan:bigint,last_seq_scan:timestamp with time zone,seq_tup_read:bigint,idx_scan:bigint,last_idx_scan:timestamp with time zone,idx_tup_fetch:bigint,n_tup_ins:bigint,n_tup_upd:bigint,n_tup_del:bigint,n_tup_hot_upd:bigint,n_tup_newpage_upd:bigint,n_live_tup:bigint,n_dead_tup:bigint,n_mod_since_analyze:bigint,n_ins_since_vacuum:bigint,last_vacuum:timestamp with time zone,last_autovacuum:timestamp with time zone,last_analyze:timestamp with time zone,last_autoanalyze:timestamp with time zone,vacuum_count:bigint,autovacuum_count:bigint,analyze_count:bigint,autoanalyze_count:bigint,total_vacuum_time:double precision,total_autovacuum_time:double precision,total_analyze_time:double precision,total_autoanalyze_time:double precision",
    ),
    (
        "pg_stat_database_conflicts",
        12275,
        "datid:oid,datname:name,confl_tablespace:bigint,confl_lock:bigint,confl_snapshot:bigint,confl_bufferpin:bigint,confl_deadlock:bigint,confl_active_logicalslot:bigint",
    ),
    (
        "pg_stat_gssapi",
        12257,
        "pid:integer,gss_authenticated:boolean,principal:text,encrypted:boolean,credentials_delegated:boolean",
    ),
    (
        "pg_stat_progress_basebackup",
        12329,
        "pid:integer,phase:text,backup_total:bigint,backup_streamed:bigint,tablespaces_total:bigint,tablespaces_streamed:bigint",
    ),
    (
        "pg_stat_progress_cluster",
        12319,
        "pid:integer,datid:oid,datname:name,relid:oid,command:text,phase:text,cluster_index_relid:oid,heap_tuples_scanned:bigint,heap_tuples_written:bigint,heap_blks_total:bigint,heap_blks_scanned:bigint,index_rebuild_count:bigint",
    ),
    (
        "pg_stat_progress_copy",
        12333,
        "pid:integer,datid:oid,datname:name,relid:oid,command:text,type:text,bytes_processed:bigint,bytes_total:bigint,tuples_processed:bigint,tuples_excluded:bigint,tuples_skipped:bigint",
    ),
    (
        "pg_stat_recovery_prefetch",
        12244,
        "stats_reset:timestamp with time zone,prefetch:bigint,hit:bigint,skip_init:bigint,skip_new:bigint,skip_fpw:bigint,skip_rep:bigint,wal_distance:integer,block_distance:integer,io_depth:integer",
    ),
    (
        "pg_stat_replication_slots",
        12266,
        "slot_name:text,spill_txns:bigint,spill_count:bigint,spill_bytes:bigint,stream_txns:bigint,stream_count:bigint,stream_bytes:bigint,total_txns:bigint,total_bytes:bigint,stats_reset:timestamp with time zone",
    ),
    (
        "pg_stat_ssl",
        12253,
        "pid:integer,ssl:boolean,version:text,cipher:text,bits:integer,client_dn:text,client_serial:numeric,issuer_dn:text",
    ),
    (
        "pg_stat_subscription",
        12248,
        "subid:oid,subname:name,worker_type:text,pid:integer,leader_pid:integer,relid:oid,received_lsn:pg_lsn,last_msg_send_time:timestamp with time zone,last_msg_receipt_time:timestamp with time zone,latest_end_lsn:pg_lsn,latest_end_time:timestamp with time zone",
    ),
    (
        "pg_stat_sys_indexes",
        12192,
        "relid:oid,indexrelid:oid,schemaname:name,relname:name,indexrelname:name,idx_scan:bigint,last_idx_scan:timestamp with time zone,idx_tup_read:bigint,idx_tup_fetch:bigint",
    ),
    (
        "pg_stat_sys_tables",
        12156,
        "relid:oid,schemaname:name,relname:name,seq_scan:bigint,last_seq_scan:timestamp with time zone,seq_tup_read:bigint,idx_scan:bigint,last_idx_scan:timestamp with time zone,idx_tup_fetch:bigint,n_tup_ins:bigint,n_tup_upd:bigint,n_tup_del:bigint,n_tup_hot_upd:bigint,n_tup_newpage_upd:bigint,n_live_tup:bigint,n_dead_tup:bigint,n_mod_since_analyze:bigint,n_ins_since_vacuum:bigint,last_vacuum:timestamp with time zone,last_autovacuum:timestamp with time zone,last_analyze:timestamp with time zone,last_autoanalyze:timestamp with time zone,vacuum_count:bigint,autovacuum_count:bigint,analyze_count:bigint,autoanalyze_count:bigint,total_vacuum_time:double precision,total_autovacuum_time:double precision,total_analyze_time:double precision,total_autoanalyze_time:double precision",
    ),
    (
        "pg_stat_wal_receiver",
        12240,
        "pid:integer,status:text,receive_start_lsn:pg_lsn,receive_start_tli:integer,written_lsn:pg_lsn,flushed_lsn:pg_lsn,received_tli:integer,last_msg_send_time:timestamp with time zone,last_msg_receipt_time:timestamp with time zone,latest_end_lsn:pg_lsn,latest_end_time:timestamp with time zone,slot_name:text,sender_host:text,sender_port:integer,conninfo:text",
    ),
    (
        "pg_stat_xact_all_tables",
        12151,
        "relid:oid,schemaname:name,relname:name,seq_scan:bigint,seq_tup_read:bigint,idx_scan:bigint,idx_tup_fetch:bigint,n_tup_ins:bigint,n_tup_upd:bigint,n_tup_del:bigint,n_tup_hot_upd:bigint,n_tup_newpage_upd:bigint",
    ),
    (
        "pg_stat_xact_sys_tables",
        12161,
        "relid:oid,schemaname:name,relname:name,seq_scan:bigint,seq_tup_read:bigint,idx_scan:bigint,idx_tup_fetch:bigint,n_tup_ins:bigint,n_tup_upd:bigint,n_tup_del:bigint,n_tup_hot_upd:bigint,n_tup_newpage_upd:bigint",
    ),
    (
        "pg_stat_xact_user_functions",
        12284,
        "funcid:oid,schemaname:name,funcname:name,calls:bigint,total_time:double precision,self_time:double precision",
    ),
    (
        "pg_stat_xact_user_tables",
        12170,
        "relid:oid,schemaname:name,relname:name,seq_scan:bigint,seq_tup_read:bigint,idx_scan:bigint,idx_tup_fetch:bigint,n_tup_ins:bigint,n_tup_upd:bigint,n_tup_del:bigint,n_tup_hot_upd:bigint,n_tup_newpage_upd:bigint",
    ),
    (
        "pg_statio_all_indexes",
        12200,
        "relid:oid,indexrelid:oid,schemaname:name,relname:name,indexrelname:name,idx_blks_read:bigint,idx_blks_hit:bigint",
    ),
    (
        "pg_statio_all_sequences",
        12213,
        "relid:oid,schemaname:name,relname:name,blks_read:bigint,blks_hit:bigint",
    ),
    (
        "pg_statio_all_tables",
        12174,
        "relid:oid,schemaname:name,relname:name,heap_blks_read:bigint,heap_blks_hit:bigint,idx_blks_read:bigint,idx_blks_hit:bigint,toast_blks_read:bigint,toast_blks_hit:bigint,tidx_blks_read:bigint,tidx_blks_hit:bigint",
    ),
    (
        "pg_statio_sys_indexes",
        12205,
        "relid:oid,indexrelid:oid,schemaname:name,relname:name,indexrelname:name,idx_blks_read:bigint,idx_blks_hit:bigint",
    ),
    (
        "pg_statio_sys_sequences",
        12218,
        "relid:oid,schemaname:name,relname:name,blks_read:bigint,blks_hit:bigint",
    ),
    (
        "pg_statio_sys_tables",
        12179,
        "relid:oid,schemaname:name,relname:name,heap_blks_read:bigint,heap_blks_hit:bigint,idx_blks_read:bigint,idx_blks_hit:bigint,toast_blks_read:bigint,toast_blks_hit:bigint,tidx_blks_read:bigint,tidx_blks_hit:bigint",
    ),
    (
        "pg_statio_user_indexes",
        12209,
        "relid:oid,indexrelid:oid,schemaname:name,relname:name,indexrelname:name,idx_blks_read:bigint,idx_blks_hit:bigint",
    ),
    (
        "pg_statio_user_sequences",
        12222,
        "relid:oid,schemaname:name,relname:name,blks_read:bigint,blks_hit:bigint",
    ),
    (
        "pg_wait_events",
        12351,
        "type:text,name:text,description:text",
    ),
];
