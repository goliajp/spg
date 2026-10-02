//! SHOW-statement executors — the MySQL/Postgres-compatible `SHOW`
//! family (TABLES / CREATE TABLE / INDEXES / STATUS / VARIABLES /
//! PROCESSLIST / DATABASES / COLUMNS). Lifted out of `lib.rs` (v7.32
//! engine modularisation). Each is dispatched from the statement
//! executor and returns a synthesised `Rows` result.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, StorageError, Value};

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// `SHOW TABLES` — one row per table in the active catalog.
    /// Column name is `name` so result-set consumers can downstream
    /// `SELECT name FROM ...` style logic if needed.
    pub(crate) fn exec_show_tables(&self) -> QueryResult {
        let columns = alloc::vec![ColumnSchema::new("name", DataType::Text, false)];
        let rows: Vec<Row<'static>> = self
            .active_catalog()
            .visible_relation_keys()
            .into_iter()
            .map(|n| Row::new(alloc::vec![Value::text(n)]))
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// v7.17.0 Phase 3.P0-59 — `SHOW CREATE TABLE <t>`. Synthesise
    /// a minimal MySQL-flavoured CREATE TABLE DDL from the
    /// catalog's TableSchema so mysqldump round-trips load against
    /// SPG without splitting init scripts.
    pub(crate) fn exec_show_create_table(&self, name: &str) -> Result<QueryResult, EngineError> {
        let t = self.active_catalog().get(name).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: name.into() })
        })?;
        // v7.39 (round 358, M16) — MySQL's own rendering. Measured on
        // MariaDB 11 against the same schema; the shape was missing more
        // than formatting:
        //   * every column DEFAULT was dropped — `b BIGINT DEFAULT 7`
        //     came back with no default at all;
        //   * every secondary index was dropped;
        //   * AUTO_INCREMENT was dropped from the identity column.
        // mysqldump round-trips a schema through exactly this statement,
        // so a client lost its defaults and its indexes without a word.
        let cols: Vec<String> = t
            .schema()
            .columns
            .iter()
            .map(|c| {
                let ty = render_mysql_type(c);
                // v7.39.2 — a NULLABLE `TIMESTAMP` prints an explicit
                // `NULL` on MySQL (`timestamp NULL DEFAULT NULL`),
                // because TIMESTAMP is NOT NULL by default there and
                // the word is what says otherwise. DATETIME, which is
                // nullable by default, prints nothing. Measured on
                // 9.7.2; SPG wrote the DATETIME form for both, so a
                // replayed dump made the column NOT NULL.
                let nullable = if !c.nullable {
                    " NOT NULL"
                } else if c.mysql_declared_timestamp {
                    " NULL"
                } else {
                    ""
                };
                let auto = if c.auto_increment {
                    " AUTO_INCREMENT"
                } else {
                    ""
                };
                // MySQL prints the declared default, and `DEFAULT NULL`
                // for a nullable column that has none; a NOT NULL column
                // without one gets nothing.
                // v7.39.2 — and a TEXT or BLOB column gets nothing
                // either, whether or not it is nullable: those types
                // cannot carry a literal default, so MySQL 9.7.2 writes
                // a bare `text` where SPG wrote `text DEFAULT NULL`
                // (measured). Replaying SPG's line into MySQL is a
                // syntax MySQL accepts but does not itself emit, so a
                // round-tripped schema stopped comparing equal.
                // JSON is NOT one of them: measured, MySQL writes
                // `json DEFAULT NULL`. The first draft grouped it with
                // the other two and the differential said so.
                let cannot_default = matches!(c.ty, DataType::Text | DataType::Bytes);
                let default = match (&c.default_text, c.nullable, c.auto_increment) {
                    (Some(d), _, _) => alloc::format!(" DEFAULT {}", mysql_default_text(d)),
                    (None, true, false) if !cannot_default => " DEFAULT NULL".into(),
                    _ => String::new(),
                };
                alloc::format!("  `{}` {}{}{}{}", c.name, ty, nullable, default, auto)
            })
            .collect();
        let mut body = cols.join(",\n");
        // Append UNIQUE / PRIMARY KEY clauses.
        for uc in &t.schema().uniqueness_constraints {
            let col_names: Vec<String> = uc
                .columns
                .iter()
                .map(|&p| {
                    t.schema().columns.get(p).map_or_else(
                        || alloc::format!("col{p}"),
                        |c| alloc::format!("`{}`", c.name),
                    )
                })
                .collect();
            // v7.40.0 — measured on MySQL 9.7.2, a KEY's column list has
            // NO space after the comma while a FOREIGN KEY's does:
            //   UNIQUE KEY `uq` (`x`,`y`),
            //   CONSTRAINT `c` FOREIGN KEY (`x`, `y`) REFERENCES …
            // and a UNIQUE KEY carries its name, which SPG omitted.
            body.push_str(",\n  ");
            if uc.is_primary_key {
                body.push_str(&alloc::format!("PRIMARY KEY ({})", col_names.join(",")));
            } else {
                let n = uc
                    .name
                    .clone()
                    .unwrap_or_else(|| crate::system_catalog::pg_unique_conname(t, uc, name));
                body.push_str(&alloc::format!(
                    "UNIQUE KEY `{n}` ({})",
                    col_names.join(",")
                ));
            }
        }
        // v7.39 (round 358, M16) — the secondary indexes, which were
        // absent entirely. MariaDB's order is PRIMARY KEY, then UNIQUE
        // KEY, then KEY; the uniqueness constraints above already
        // emitted the first two, so the plain ones follow here.
        // MariaDB's order is PRIMARY KEY, then UNIQUE KEY, then KEY, so
        // the unique ones go out first.
        for unique_pass in [true, false] {
            for idx in t.indices() {
                if idx.is_unique != unique_pass {
                    continue;
                }
                let col = t.schema().columns.get(idx.column_position).map_or_else(
                    || alloc::format!("col{}", idx.column_position),
                    |c| alloc::format!("`{}`", c.name),
                );
                // An index that merely backs a declared UNIQUE constraint
                // was already printed by the loop above.
                // v7.40.0 — by the index's WHOLE column list, and against
                // a constraint's whole list. This compared a
                // single-element slice, so the two single-column indexes
                // SPG builds to back a COMPOSITE key matched nothing and
                // were printed as two extra `KEY` lines — internal names
                // and all — beside the `PRIMARY KEY (a,b)` they belong to.
                let positions: Vec<usize> = core::iter::once(idx.column_position)
                    .chain(idx.extra_column_positions.iter().copied())
                    .collect();
                // Exactly `catalog_indexes`'s rule: SPG's own probe index
                // for a constraint's non-leading columns is nobody's
                // declared index, and a constraint's backing index has
                // already been printed above — but only when its columns
                // ARE the constraint's. `constraint_backing` alone is not
                // that claim; it only says the lookup is worth doing.
                let backs_constraint = idx.constraint_internal
                    || (idx.constraint_backing
                        && t.schema()
                            .uniqueness_constraints
                            .iter()
                            .any(|uc| uc.columns == positions));
                if backs_constraint {
                    continue;
                }
                let kw = if idx.is_unique { "UNIQUE KEY" } else { "KEY" };
                // v7.40.0 — and its declared prefix, as MySQL prints it.
                let col = match idx.prefix_len {
                    Some(p) => alloc::format!("{col}({p})"),
                    None => col,
                };
                body.push_str(",\n  ");
                body.push_str(&alloc::format!("{kw} `{}` ({col})", idx.name));
            }
        }
        // Foreign keys.
        for (fk_i, fk) in t.schema().foreign_keys.iter().enumerate() {
            let local: Vec<String> = fk
                .local_columns
                .iter()
                .map(|&p| {
                    t.schema().columns.get(p).map_or_else(
                        || alloc::format!("col{p}"),
                        |c| alloc::format!("`{}`", c.name),
                    )
                })
                .collect();
            let parent_cols: Vec<String> =
                if let Some(parent) = self.active_catalog().get_written(&fk.parent_table, true) {
                    fk.parent_columns
                        .iter()
                        .map(|&p| {
                            parent.schema().columns.get(p).map_or_else(
                                || alloc::format!("col{p}"),
                                |c| alloc::format!("`{}`", c.name),
                            )
                        })
                        .collect()
                } else {
                    fk.parent_columns
                        .iter()
                        .map(|p| alloc::format!("col{p}"))
                        .collect()
                };
            // v7.40.0 — MySQL 9.7.2 always NAMES the constraint here,
            // and generates `<table>_ibfk_<n>` (1-based) when the user
            // did not (measured). SPG emitted the bare `FOREIGN KEY`,
            // so a dump read back by a tool that matches constraints by
            // name found none.
            //
            // The column lists keep their spaces: measured, MySQL writes
            // `FOREIGN KEY (`x`, `y`) REFERENCES `p` (`a`, `b`)` with
            // them and a KEY's list without — its own inconsistency, and
            // matching it is the point.
            let fk_name = fk
                .name
                .clone()
                .unwrap_or_else(|| alloc::format!("{name}_ibfk_{}", fk_i + 1));
            body.push_str(",\n  ");
            body.push_str(&alloc::format!(
                "CONSTRAINT `{fk_name}` FOREIGN KEY ({}) REFERENCES `{}` ({})",
                local.join(", "),
                fk.parent_table,
                parent_cols.join(", ")
            ));
        }
        // v7.39 (round 358, M16) — the AUTO_INCREMENT table option, which
        // is the next value the table would hand out (MariaDB prints
        // `AUTO_INCREMENT=3` after two rows).
        // v7.39.2 — and only once the table has handed one out: MySQL
        // 9.7.2 omits the option entirely while the next value is still
        // 1 (measured), where SPG printed `AUTO_INCREMENT=1` on a table
        // that had never been written to.
        let auto_opt = t
            .schema()
            .columns
            .iter()
            .position(|c| c.auto_increment)
            .and_then(|i| t.next_auto_value(i))
            .filter(|n| *n > 1)
            .map_or_else(String::new, |n| alloc::format!(" AUTO_INCREMENT={n}"));
        let ddl = alloc::format!(
            "CREATE TABLE `{}` (\n{}\n) ENGINE=InnoDB{} DEFAULT CHARSET=utf8mb4 \
             COLLATE={}",
            name,
            body,
            auto_opt,
            // v7.40.0 — MySQL 9.7.2 ends the options with the table's
            // collation, and SPG stopped at the charset. A table created
            // without an explicit one takes the server's, which is the
            // same value `SHOW VARIABLES LIKE 'collation_server'` gives.
            crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION
        );
        let columns = alloc::vec![
            ColumnSchema::new("Table", DataType::Text, false),
            ColumnSchema::new("Create Table", DataType::Text, false),
        ];
        let rows = alloc::vec![Row::new(alloc::vec![
            Value::text::<String>(name.into()),
            Value::text(ddl),
        ])];
        Ok(QueryResult::Rows { columns, rows })
    }

    /// v7.17.0 Phase 3.P0-60 — `SHOW INDEXES FROM <t>`.
    ///
    /// v7.39.10 — the whole row, and the primary key told apart.
    ///
    /// Three things were wrong, measured against MySQL 9.7.2 on the
    /// published 7.39.9 image, same table, same client:
    ///
    /// ```text
    ///                              MySQL 9.7.2      spg 7.39.9
    ///   Key_name of the PK           PRIMARY          f1_pkey
    ///   Non_unique of the PK           0                1
    ///   columns returned              15                7
    /// ```
    ///
    /// `Non_unique = 1` on a PRIMARY KEY is a wrong VALUE, not a
    /// spelling: a tool reading it concludes the key is not unique.
    /// It came from `!idx.is_unique`, and SPG does not carry the
    /// primary key's uniqueness on the index — it lives in the table's
    /// uniqueness constraints, where `is_primary_key` says so.
    ///
    /// MySQL names every primary key `PRIMARY`, so a migration tool
    /// looking for that name found nothing; and `SHOW INDEX` has a
    /// fixed fifteen-column shape that clients read BY POSITION, so
    /// seven columns is not a subset, it is a different result.
    ///
    /// The values SPG has no answer for are MySQL's own for a table it
    /// has not analysed: `Cardinality = 0`, `Sub_part` and `Packed`
    /// NULL, empty `Comment` / `Index_comment`, `Visible = YES`,
    /// `Expression` NULL — all copied from a 9.7.2 run rather than
    /// invented.
    pub(crate) fn exec_show_indexes(&self, name: &str) -> Result<QueryResult, EngineError> {
        let t = self.active_catalog().get(name).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: name.into() })
        })?;
        let columns = alloc::vec![
            ColumnSchema::new("Table", DataType::Text, false),
            ColumnSchema::new("Non_unique", DataType::Int, false),
            ColumnSchema::new("Key_name", DataType::Text, false),
            ColumnSchema::new("Seq_in_index", DataType::Int, false),
            ColumnSchema::new("Column_name", DataType::Text, false),
            ColumnSchema::new("Collation", DataType::Text, true),
            ColumnSchema::new("Cardinality", DataType::BigInt, true),
            ColumnSchema::new("Sub_part", DataType::Int, true),
            ColumnSchema::new("Packed", DataType::Text, true),
            ColumnSchema::new("Null", DataType::Text, false),
            ColumnSchema::new("Index_type", DataType::Text, false),
            ColumnSchema::new("Comment", DataType::Text, false),
            ColumnSchema::new("Index_comment", DataType::Text, false),
            ColumnSchema::new("Visible", DataType::Text, false),
            ColumnSchema::new("Expression", DataType::Text, true),
        ];
        // v7.40.0 — the rows come from `catalog_indexes`, the one
        // table that already knew how to tell a constraint's index
        // from a declared one, and how to synthesise the row for a
        // constraint SPG enforces without a single covering index.
        //
        // The walk this replaces read `t.indices()` and matched the
        // primary key by comparing an index's column list to the
        // constraint's. That works only when ONE storage index covers
        // the whole key. Measured against MySQL 9.7.2 with
        // `PRIMARY KEY (a, b)`, SPG had two — `mc_i_a_pkey_0_0` and
        // `mc_i_b_pkey_0_1` — neither matching, so the key was
        // reported as two unrelated single-column indexes, both
        // `Non_unique = 1`, and no row said `PRIMARY` at all. That is
        // the v7.39.10 defect returning through the composite door.
        let all = crate::system_catalog::catalog_indexes(self.active_catalog());
        let mut push_index = |idx: &crate::system_catalog::CatalogIndex,
                              rows: &mut Vec<Row<'static>>| {
            let key_name = crate::system_catalog::mysql_index_name(idx);
            for (seq, pos) in idx.columns.iter().enumerate() {
                let col = t
                    .schema()
                    .columns
                    .get(*pos)
                    .map_or("?".into(), |c| c.name.clone());
                let nullable = t.schema().columns.get(*pos).is_none_or(|c| c.nullable);
                rows.push(Row::new(alloc::vec![
                    Value::text::<String>(name.into()),
                    Value::Int(i32::from(!idx.is_unique)),
                    Value::text(key_name.clone()),
                    Value::Int(i32::try_from(seq + 1).unwrap_or(1)),
                    Value::text(col),
                    Value::text("A"),
                    Value::BigInt(0),
                    // v7.40.0 — Sub_part: the declared prefix, `KEY kb
                    // (b(4))`. It was always NULL because the parser
                    // dropped the length.
                    prefix_of(&idx.name, self.active_catalog(), name)
                        .filter(|_| seq == 0)
                        .map_or(Value::Null, |p| {
                            Value::Int(i32::try_from(p).unwrap_or(0))
                        }),
                    Value::Null,
                    Value::text(if nullable {
                        "YES".into()
                    } else {
                        String::new()
                    }),
                    Value::text("BTREE"),
                    Value::text(String::new()),
                    Value::text(String::new()),
                    Value::text("YES"),
                    Value::Null,
                ]));
            }
        };
        let mut rows: Vec<Row<'static>> = Vec::new();
        // PRIMARY first, as MySQL lists it.
        for idx in all.iter().filter(|i| i.table == name && i.is_primary) {
            push_index(idx, &mut rows);
        }
        for idx in all.iter().filter(|i| i.table == name && !i.is_primary) {
            push_index(idx, &mut rows);
        }
        Ok(QueryResult::Rows { columns, rows })
    }

    /// v7.17.0 Phase 3.P0-61 — `SHOW STATUS`. Returns canonical
    /// MySQL server-status counters (2-column `(Variable_name,
    /// Value)`).
    pub(crate) fn exec_show_status(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("Variable_name", DataType::Text, false),
            ColumnSchema::new("Value", DataType::Text, false),
        ];
        let pairs: &[(&str, &str)] = &[
            ("Uptime", "0"),
            ("Threads_connected", "1"),
            ("Threads_running", "1"),
            ("Questions", "0"),
            ("Slow_queries", "0"),
            ("Opened_tables", "0"),
            ("Innodb_buffer_pool_pages_total", "0"),
        ];
        let rows: Vec<Row<'static>> = pairs
            .iter()
            .map(|(k, v)| {
                Row::new(alloc::vec![
                    Value::text::<String>((*k).into()),
                    Value::text::<String>((*v).into())
                ])
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// v7.17.0 Phase 3.P0-61 — `SHOW VARIABLES`. Returns server-side
    /// variables MySQL/MariaDB clients probe at connect time.
    ///
    /// v7.40.11 — the constant part of the inventory moved to
    /// `mysql_vars::CONSTANT`, which the `@@name` surface renders from
    /// too. It used to be a second table maintained by hand beside that
    /// one, and every release found another name in one and not the
    /// other. What made that expensive rather than untidy: measured,
    /// Connector/J 9.4.0 opens a connection by reading NINETEEN
    /// variables in a single statement, and seven of them were absent
    /// here — so the driver never got a session at all, failing in
    /// `createNewIO` with `Unknown system variable
    /// 'auto_increment_increment'`.
    pub(crate) fn exec_show_variables(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("Variable_name", DataType::Text, false),
            ColumnSchema::new("Value", DataType::Text, false),
        ];
        // The names this engine computes rather than declares. They are
        // not in `CONSTANT` because their value is a fact about THIS
        // session or THIS engine; the `@@` surface computes the same
        // four the same way.
        let computed: [(&str, String); 5] = [
            // v7.39.2 — live, and truthful. It said `0`, which claims
            // names are compared with case and stored as written; SPG
            // folds an unquoted one, so `0` was never right for a MySQL
            // session.
            (
                "lower_case_table_names",
                String::from(if self.folds_relation_names() {
                    "1"
                } else {
                    "0"
                }),
            ),
            // v7.40.11 — one session has ONE zone. `SET time_zone`
            // stores it under this name and the PostgreSQL spelling
            // stores the same zone under `timezone`, so this reads the
            // canonical one; `SYSTEM` when nothing has set a zone, which
            // is MySQL 9.7.2's own default (measured) and what every
            // mysqldump preamble reads back on its fifth line.
            (
                "time_zone",
                String::from(self.session_param("timezone").unwrap_or("SYSTEM")),
            ),
            // v7.39 — the LIVE level, via the one function all three
            // surfaces now ask. This held the literal `REPEATABLE-READ`
            // (MySQL's default) while the engine ran read committed and
            // `@@transaction_isolation` held a second literal saying so;
            // `current_setting()` held a third on the PG side. One
            // question, three hard-coded answers, two of them wrong —
            // and the one a client is most likely to trust is the one
            // that promises a snapshot it does not have.
            //
            // Whether the MySQL dialect should DEFAULT to REPEATABLE
            // READ (MySQL 9.7.2 does; SPG implements RR — `transaction.rs`
            // caches the BEGIN snapshot for RR/SERIALIZABLE) is a
            // behavioural change with its own verification, tracked
            // separately. Reporting truthfully does not wait on it.
            (
                "transaction_isolation",
                String::from(self.current_isolation_level().as_mysql_str()),
            ),
            // v7.40.11 — MySQL lists this among its 655 and SPG answered
            // it on `@@` only, which is the drift this inventory exists
            // to end.
            (
                "warning_count",
                alloc::format!("{}", self.mysql_warning_count()),
            ),
            // v7.40.11 — Connector/J reads this before EVERY statement,
            // to decide whether the connection may be routed read-only,
            // so an engine that does not answer it cannot run a single
            // JDBC query (measured: `Unknown system variable
            // 'transaction_read_only'` on a CREATE TABLE).
            //
            // The SESSION default, not the open transaction's mode. The
            // two engines genuinely differ and this surface has to match
            // the one it claims to be: measured, MySQL 9.7.2 answers 0
            // inside `START TRANSACTION READ ONLY` and 1 after
            // `SET SESSION transaction_read_only=1`, while PostgreSQL
            // 18.6 answers `on` inside `BEGIN READ ONLY` and `off` after
            // it commits. `transaction_read_only()` implements PG's
            // reading and stays on the PG surface; MySQL's question is
            // the one `default_read_only()` answers.
            (
                "transaction_read_only",
                String::from(if self.default_read_only() {
                    "ON"
                } else {
                    "OFF"
                }),
            ),
        ];
        // Live values must not be shadowed by a stale copy in the
        // session map: `SET transaction_isolation` records a string
        // there, and reporting it back would hide what the engine
        // actually runs. `time_zone` and the character-set names are the
        // other way round — the session's own value IS the answer.
        let live = |k: &str| {
            matches!(
                k,
                "lower_case_table_names"
                    | "transaction_isolation"
                    | "transaction_read_only"
                    | "warning_count"
            )
        };
        let mut named: Vec<(&str, String)> = Vec::new();
        for &(k, v) in crate::mysql_vars::CONSTANT {
            // v7.39 — a canonical name used to report its DEFAULT here
            // forever, because the session-parameter loop below skips
            // any name already in this table. So `SET sql_mode =
            // 'NO_ZERO_DATE'` was honoured by `@@sql_mode` and ignored
            // by `SHOW VARIABLES`, which went on naming the default —
            // and the same held for every other canonical name,
            // `SET NAMES` included. Measured on MySQL 9.7.2: after
            // `SET sql_mode='NO_ZERO_DATE'` both surfaces answer
            // `NO_ZERO_DATE`.
            let value = self
                .sess()
                .session_params
                .get(k)
                .map_or_else(|| String::from(v.show()), Clone::clone);
            named.push((k, value));
        }
        for (k, v) in computed {
            let value = if live(k) {
                v
            } else {
                self.sess().session_params.get(k).map_or(v, Clone::clone)
            };
            named.push((k, value));
        }
        // Session-set parameters surface here too — except the ones that
        // are PostgreSQL's and not MySQL's.
        //
        // v7.40.11 — this listing was carrying names MySQL 9.7.2 does
        // not have, three ways, all of them written by SPG itself
        // rather than by the client:
        //
        //   spg.database                    every mysql-wire session
        //   work_mem                        a `-c work_mem=…` at boot
        //   default_transaction_read_only   `SET transaction_read_only=1`
        //
        // Not one of MySQL's 655 names contains a dot (measured), and
        // its `default%` and `work%` listings share nothing with these.
        // MySQL refuses to SET a name it does not know, so a tool that
        // dumps this listing and replays it produced statements no
        // MySQL would accept.
        //
        // The rule: a dotted name is PostgreSQL's custom-GUC spelling,
        // and a name PostgreSQL's own inventory knows while this one
        // does not is a PostgreSQL setting. Both still answer on
        // `SHOW` / `current_setting`, which is where they belong. A
        // name that reaches BOTH engines is in the inventory above and
        // was pushed before this loop, so it is not reachable here.
        for (k, v) in &self.sess().session_params {
            // Both PostgreSQL tables, because they are not the same
            // list: `canonical_gucs` is what `SHOW` and `pg_settings`
            // render, and `PG_GUC_CONTEXTS` is the fuller catalogue —
            // `default_transaction_read_only` is only in the second, and
            // asking one of them let it through.
            let postgres_only = !crate::mysql_vars::shared_with_postgresql(k)
                && (k.contains('.')
                    || crate::guc_catalog::guc_context(k).is_some()
                    || crate::system_catalog::canonical_gucs()
                        .iter()
                        .any(|g| g.0.eq_ignore_ascii_case(k)));
            if !postgres_only && !named.iter().any(|(n, _)| n.eq_ignore_ascii_case(k)) {
                named.push((k.as_str(), v.clone()));
            }
        }
        // MySQL 9.7.2 answers `SHOW VARIABLES` sorted by name — measured
        // across all 655 of its rows — and a client that renders the
        // listing shows it in whatever order it arrives.
        named.sort_by(|a, b| a.0.cmp(b.0));
        let rows: Vec<Row<'static>> = named
            .into_iter()
            .map(|(k, v)| Row::new(alloc::vec![Value::text::<String>(k.into()), Value::text(v),]))
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// r1067 — `SHOW VARIABLES LIKE 'pattern'`: the full listing
    /// filtered by MySQL LIKE semantics on Variable_name (`%` any run,
    /// `_` any one char, case-insensitive — MySQL system variable
    /// names compare caselessly).
    pub(crate) fn exec_show_variables_like(&self, pattern: &str) -> QueryResult {
        let QueryResult::Rows { columns, rows } = self.exec_show_variables() else {
            unreachable!("exec_show_variables always answers Rows");
        };
        let rows = rows
            .into_iter()
            .filter(|r| match r.values.first() {
                Some(Value::Text(name)) => mysql_like_ci(name, pattern),
                _ => false,
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// v7.17.0 Phase 3.P0-62 — `SHOW PROCESSLIST`.
    ///
    /// v7.39 (round 317, V36) — the LIVE connections, read through the
    /// same activity provider `spg_stat_activity` uses. It used to be a
    /// single hardcoded row (`Id` 1, user "postgres", Info
    /// "SHOW PROCESSLIST") no matter how many clients were attached, so
    /// the one MySQL surface an operator reaches for to find a runaway
    /// connection could never show one. Measured against MariaDB 11: `Id`
    /// is the connection's own `CONNECTION_ID()`, an idle connection
    /// reports Command `Sleep` with NULL `Info`, and a busy one reports
    /// `Query` with the statement text.
    ///
    /// A host with no provider registered (the embedded path, which has
    /// exactly one logical connection and no registry) keeps the single
    /// self row.
    pub(crate) fn exec_show_processlist(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("Id", DataType::Int, false),
            ColumnSchema::new("User", DataType::Text, false),
            ColumnSchema::new("Host", DataType::Text, false),
            ColumnSchema::new("db", DataType::Text, true),
            ColumnSchema::new("Command", DataType::Text, false),
            ColumnSchema::new("Time", DataType::Int, false),
            ColumnSchema::new("State", DataType::Text, true),
            ColumnSchema::new("Info", DataType::Text, true),
        ];
        let Some(provider) = self.activity_provider else {
            let rows = alloc::vec![Row::new(alloc::vec![
                Value::Int(1),
                Value::text("postgres"),
                Value::text("localhost"),
                Value::text("postgres"),
                Value::text::<String>("Query".into()),
                Value::Int(0),
                Value::text::<String>("executing".into()),
                Value::text::<String>("SHOW PROCESSLIST".into()),
            ])];
            return QueryResult::Rows { columns, rows };
        };
        let rows: Vec<Row<'static>> = provider()
            .into_iter()
            .map(|r| {
                let idle = r.current_sql.is_empty();
                Row::new(alloc::vec![
                    Value::Int(i32::try_from(r.pid).unwrap_or(i32::MAX)),
                    Value::text(r.user),
                    // Measured on MariaDB 11: `Host` is `addr:port` for a
                    // TCP client and `localhost` for a unix socket. SPG
                    // reported a hardcoded "localhost" for every row.
                    if r.client_addr.is_empty() {
                        Value::text("localhost")
                    } else {
                        Value::text(alloc::format!("{}:{}", r.client_addr, r.client_port))
                    },
                    // …and `db` is the database that connection selected,
                    // NULL when it selected none. This was hardcoded
                    // "postgres".
                    if r.database.is_empty() {
                        Value::Null
                    } else {
                        Value::text(r.database)
                    },
                    Value::text(if idle { "Sleep" } else { "Query" }),
                    Value::Int(i32::try_from(r.elapsed_us / 1_000_000).unwrap_or(i32::MAX)),
                    if r.wait_event.is_empty() {
                        Value::Null
                    } else {
                        Value::text(r.wait_event)
                    },
                    if idle {
                        Value::Null
                    } else {
                        Value::text(r.current_sql)
                    },
                ])
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// v7.39 (round 318, V51) — MySQL `KILL [CONNECTION | QUERY] <id>`.
    /// The statement did not exist at all before this, so a MySQL client
    /// (or a DBA following MariaDB's own advice for dropping a runaway
    /// connection) got a syntax error.
    ///
    /// MariaDB 11 measured: an id no connection carries is
    /// `ERROR 1094 (HY000) Unknown thread id: N`; killing your own
    /// connection succeeds and then reports
    /// `ERROR 1927 (70100) Connection was killed` on the way out.
    /// The host registry answers whether the id is live — the engine has
    /// no connection registry of its own, and without a host hook
    /// (embedded) there are no connections, so every id is unknown.
    pub(crate) fn exec_kill(
        &mut self,
        query_only: bool,
        id: &spg_sql::ast::Expr,
    ) -> Result<QueryResult, crate::EngineError> {
        let target = {
            let empty: Vec<ColumnSchema> = alloc::vec::Vec::new();
            let ctx = self.ev_ctx(&empty, None);
            let dummy = Row::new(alloc::vec::Vec::new());
            crate::eval::eval_expr(id, &dummy, &ctx).map_err(crate::EngineError::Eval)?
        };
        let target = match target {
            Value::Int(n) => i64::from(n),
            Value::BigInt(n) => n,
            Value::SmallInt(n) => i64::from(n),
            other => {
                return Err(crate::EngineError::Unsupported(alloc::format!(
                    "KILL expects a connection id, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                )));
            }
        };
        let Ok(target) = u32::try_from(target) else {
            return Err(crate::EngineError::UnknownThreadId(u32::MAX));
        };
        let signalled = crate::host::signal_backend(target, !query_only);
        if !signalled {
            return Err(crate::EngineError::UnknownThreadId(target));
        }
        // Killing your own connection works — and then you are told so.
        // Only the CONNECTION form ends the session; KILL QUERY on
        // yourself just cancels the statement you are already past.
        if !query_only && crate::host::backend_pid() == target {
            return Err(crate::EngineError::ConnectionKilled);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// v7.17.0 Phase 3.P0-58 — `SHOW DATABASES` / `SHOW SCHEMAS`.
    /// SPG is single-database so the result is the canonical MySQL
    /// set every mysql/MariaDB client expects at connect time:
    /// `information_schema`, `mysql`, `performance_schema`, `sys`,
    /// plus a `postgres` slot so dual-stack callers find their
    /// PG-compatible database too.
    pub(crate) fn exec_show_databases(&self) -> QueryResult {
        let columns = alloc::vec![ColumnSchema::new("Database", DataType::Text, false)];
        // v7.39.2 — the REAL databases, from the same place `pg_database`
        // reads them, plus MySQL's system schemas.
        //
        // It was a fixed list, so a database this server had just been
        // asked to create was absent from it while `pg_database` listed
        // it — the two wires answering the same question differently.
        // That is the defect sentori reported against 7.38.18 for
        // `pg_database` itself ("a migration tool's 'does this database
        // exist', and a backup script that enumerates all"); the MySQL
        // spelling of the question was never given the same treatment.
        //
        // The names are aliases onto one database (see `CREATE
        // DATABASE`), which is what makes listing them honest rather
        // than a promise of isolation.
        let rows: Vec<Row<'static>> = self
            .listed_database_names()
            .into_iter()
            .map(|n| Row::new(alloc::vec![Value::text(n)]))
            .collect();
        QueryResult::Rows { columns, rows }
    }

    /// `SHOW COLUMNS FROM <table>` — one row per column with the
    /// declared name, SQL type rendering, and nullability flag.
    pub(crate) fn exec_show_columns(&self, table_name: &str) -> Result<QueryResult, EngineError> {
        let table =
            self.active_catalog()
                .get(table_name)
                .ok_or_else(|| StorageError::TableNotFound {
                    name: table_name.into(),
                })?;
        // v7.39.2 — `SHOW COLUMNS` (and `DESCRIBE`, its synonym) is the
        // most-used introspection command on MySQL — SQLAlchemy's mysql
        // dialect reflects with it — and it answers six columns there:
        // Field, Type, Null, Key, Default, Extra. SPG answered three of
        // its own (`name` / `type` / a raw 0-or-1 `nullable`), so a tool
        // reading `row['Default']` or `row['Extra']` found no such key
        // and could not learn a column's default, its key membership, or
        // that it is AUTO_INCREMENT.
        //
        // The fixture that covered this asserted SPG's own three columns
        // while its header said "a live MariaDB 11 run" — MariaDB
        // answers the same six MySQL does.
        //
        // `SHOW COLUMNS` is not PostgreSQL syntax at all, so a non-MySQL
        // session keeps the shape it had.
        if self.sess().speaks_mysql {
            let columns = alloc::vec![
                ColumnSchema::new("Field", DataType::Text, false),
                ColumnSchema::new("Type", DataType::Text, false),
                ColumnSchema::new("Null", DataType::Text, false),
                ColumnSchema::new("Key", DataType::Text, false),
                ColumnSchema::new("Default", DataType::Text, true),
                ColumnSchema::new("Extra", DataType::Text, false),
            ];
            let rows: Vec<Row<'static>> = table
                .schema()
                .columns
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    // Measured on MySQL 9.7.2: an AUTO_INCREMENT column
                    // and a generated one both show NULL here and say
                    // what they are in Extra; a clock default is spelled
                    // CURRENT_TIMESTAMP, unquoted, and marked
                    // DEFAULT_GENERATED.
                    let default = if c.auto_increment || c.generated_stored_expr.is_some() {
                        Value::Null
                    } else {
                        match &c.default_text {
                            Some(d)
                                if d.eq_ignore_ascii_case("current_timestamp")
                                    || d.eq_ignore_ascii_case("now()") =>
                            {
                                Value::text("CURRENT_TIMESTAMP")
                            }
                            Some(d) => Value::text(d.clone()),
                            None => Value::Null,
                        }
                    };
                    let extra = if c.auto_increment {
                        "auto_increment"
                    } else if c.generated_stored_expr.is_some() {
                        "STORED GENERATED"
                    } else if c.default_text.as_deref().is_some_and(|d| {
                        d.eq_ignore_ascii_case("current_timestamp")
                            || d.eq_ignore_ascii_case("now()")
                    }) {
                        "DEFAULT_GENERATED"
                    } else {
                        ""
                    };
                    Row::new(alloc::vec![
                        Value::text(c.name.clone()),
                        Value::text(render_mysql_type(c)),
                        Value::text::<&str>(if c.nullable { "YES" } else { "NO" }),
                        Value::text::<&str>(crate::system_catalog::mysql_column_key(table, i)),
                        default,
                        Value::text::<&str>(extra),
                    ])
                })
                .collect();
            return Ok(QueryResult::Rows { columns, rows });
        }
        let columns = alloc::vec![
            ColumnSchema::new("name", DataType::Text, false),
            ColumnSchema::new("type", DataType::Text, false),
            ColumnSchema::new("nullable", DataType::Bool, false),
        ];
        let rows: Vec<Row<'static>> = table
            .schema()
            .columns
            .iter()
            .map(|c| {
                Row::new(alloc::vec![
                    Value::text(c.name.clone()),
                    Value::text(alloc::format!("{}", c.ty)),
                    Value::Bool(c.nullable),
                ])
            })
            .collect();
        Ok(QueryResult::Rows { columns, rows })
    }
}

// ---- CREATE TABLE / data-type DDL rendering (lib.rs split 14) ----

/// v6.5.4 — synthesise a `CREATE TABLE` statement from catalog
/// state. Round-trips through `Engine::execute` to recreate the
/// same schema (sans data + indexes — indexes are emitted as a
/// separate `CREATE INDEX` chain in `spg_database_ddl`).
pub(crate) fn render_create_table(name: &str, columns: &[ColumnSchema]) -> String {
    let mut out = alloc::format!("CREATE TABLE {name} (");
    for (i, col) in columns.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&col.name);
        out.push(' ');
        out.push_str(&render_data_type(col.ty));
        if !col.nullable {
            out.push_str(" NOT NULL");
        }
        if col.auto_increment {
            out.push_str(" AUTO_INCREMENT");
        }
    }
    out.push(')');
    out
}

/// v7.39 (round 389, epic P4a) — the MySQL integer-family base name a
/// column reports, from its declared width annotation (TINYINT / MEDIUMINT,
/// and the widened SMALLINT / INT UNSIGNED) or, absent one, its storage
/// tag. `None` for a non-integer column. Shared by `render_mysql_type`
/// (the `column_type` form) and `mysql_data_type_text` (the bare
/// `data_type` form).
pub(crate) fn mysql_int_base_name(
    ty: DataType,
    width: Option<spg_storage::MysqlIntWidth>,
) -> Option<&'static str> {
    use spg_storage::MysqlIntWidth as W;
    match width {
        Some(W::Tiny) => Some("tinyint"),
        Some(W::Small) => Some("smallint"),
        Some(W::Medium) => Some("mediumint"),
        Some(W::Int) => Some("int"),
        // v7.39 (round 471, epic P4b) — BIGINT UNSIGNED stores as Numeric;
        // the marker is what keeps it reporting as a bigint.
        Some(W::Big) => Some("bigint"),
        None => match ty {
            DataType::SmallInt => Some("smallint"),
            DataType::Int => Some("int"),
            DataType::BigInt => Some("bigint"),
            _ => None,
        },
    }
}

/// v7.39 (round 358, M16) — MySQL's spelling of a column type: lower
/// case, with the display width MariaDB prints (`int(11)`, `bigint(20)`),
/// the narrow name (`tinyint(4)`, `mediumint(9)`) and the ` unsigned`
/// suffix (round 389, epic P4a).
/// v7.39.2 — a temporal type carries its declared fractional-seconds
/// precision in `COLUMN_TYPE`, `SHOW COLUMNS` and `SHOW CREATE TABLE`:
/// `datetime(3)`, `timestamp(3)`, `time(6)` (measured on MySQL 9.7.2).
/// SPG stored the precision — it truncates on write and pads on render
/// — and then printed the bare name, so a client reading the type back
/// saw a column that behaved one way and described itself another. A
/// bare spelling is precision 0 there and prints no parentheses.
fn mysql_temporal_with_fsp(base: &str, col: &ColumnSchema) -> String {
    match col.mysql_fsp {
        Some(n) if n > 0 => alloc::format!("{base}({n})"),
        _ => alloc::string::String::from(base),
    }
}

pub(crate) fn render_mysql_type(col: &ColumnSchema) -> String {
    if let Some(base) = mysql_int_base_name(col.ty, col.mysql_int_width) {
        // v7.39.2 — no display width. SPG advertises itself as MySQL
        // 9.7.2 (one constant, `MYSQL_SERVER_VERSION`), and MySQL
        // dropped the integer display width in 8.0.19: `int`, `bigint`,
        // `int unsigned`. This rendering was calibrated against MariaDB,
        // which keeps `int(11)` — so SPG spelled types as an engine it
        // does not claim to be, and a reflection reading the width back
        // recovered a length MySQL never reports.
        //
        // `tinyint(1)` is NOT this case: it survives in MySQL because it
        // is how BOOLEAN is spelled, and it is rendered from
        // `DataType::Bool` below rather than through the width table.
        let mut s = alloc::string::String::from(base);
        if col.is_unsigned {
            s.push_str(" unsigned");
        }
        return s;
    }
    // v7.39.3 — a declared `(m,d)` is part of the type MySQL reports,
    // and it is not cosmetic: it rounds on write.
    if let Some((m, d)) = col.mysql_float_md
        && matches!(col.ty, DataType::Float | DataType::Real)
    {
        let base = if matches!(col.ty, DataType::Real) {
            "float"
        } else {
            "double"
        };
        return alloc::format!("{base}({m},{d})");
    }
    match col.ty {
        DataType::Float => "double".into(),
        DataType::Real => "float".into(),
        DataType::Text => "text".into(),
        DataType::Varchar(n) => alloc::format!("varchar({n})"),
        DataType::Char(n) => alloc::format!("char({n})"),
        DataType::Bool => "tinyint(1)".into(),
        DataType::Numeric { precision, scale } => alloc::format!("decimal({precision},{scale})"),
        DataType::Date => "date".into(),
        // v7.39.2 — the DECLARED spelling. MySQL 9.7.2 and MariaDB
        // 12.3.3 both keep `timestamp` and `datetime` apart here, and
        // SPG said `datetime` to both, so a dump and reload changed the
        // column's type without a word.
        DataType::Timestamp | DataType::Timestamptz => {
            let base = if col.mysql_declared_timestamp {
                "timestamp"
            } else {
                "datetime"
            };
            mysql_temporal_with_fsp(base, col)
        }
        DataType::Time => mysql_temporal_with_fsp("time", col),
        DataType::Bytes => "blob".into(),
        DataType::Json | DataType::Jsonb => "json".into(),
        // Anything without a MySQL spelling keeps SPG's own, lower-cased.
        other => render_data_type(other).to_ascii_lowercase(),
    }
}

/// MariaDB prints `current_timestamp()` for the clock default and an
/// unquoted number for a numeric one; anything else goes through as the
/// stored text.
fn mysql_default_text(d: &str) -> String {
    let t = d.trim();
    // v7.40.0 — a PostgreSQL cast suffix is not part of a MySQL
    // default. The catalog stores the default's SOURCE TEXT, and a
    // `varchar` default arrives as `'z'::character varying`; MySQL
    // 9.7.2 writes `DEFAULT 'z'` (measured). SPG printed the cast,
    // so a `SHOW CREATE TABLE` fed back to MySQL would not parse.
    let t = t
        .rsplit_once("::")
        .filter(|(head, _)| {
            // Only when the head is a complete literal — a `::` inside
            // one is not a cast.
            let h = head.trim_end();
            h.len() >= 2 && h.starts_with('\'') && h.ends_with('\'')
        })
        .map_or(t, |(head, _)| head.trim_end());
    // v7.39.2 — MySQL 9.7.2 writes `DEFAULT CURRENT_TIMESTAMP`, upper
    // case and without parentheses; the parenthesised lower-case form
    // this used to emit is MariaDB's, and SPG claims to be MySQL.
    if t.eq_ignore_ascii_case("current_timestamp") || t.eq_ignore_ascii_case("now()") {
        return "CURRENT_TIMESTAMP".into();
    }
    // And a literal default is QUOTED there — `DEFAULT '5'`, not
    // `DEFAULT 5` — measured across the numeric and string types alike.
    // A quoted one keeps the quotes it was written with.
    if t.starts_with('\'') || t.eq_ignore_ascii_case("NULL") {
        return alloc::string::String::from(t);
    }
    alloc::format!("'{t}'")
}

/// v7.40.0 — the declared MySQL prefix of a named index on a table.
///
/// `catalog_indexes` synthesises rows for constraints that have no
/// storage index, so it cannot carry one; the length lives on the
/// storage index and is looked up by name.
fn prefix_of(idx_name: &str, cat: &spg_storage::Catalog, table: &str) -> Option<u32> {
    cat.get(table)?
        .indices()
        .iter()
        .find(|i| i.name == idx_name)?
        .prefix_len
}

fn render_data_type(ty: DataType) -> String {
    match ty {
        // v8.0 — `void` is never a column type, so this renderer (which
        // names column types for SHOW CREATE TABLE / SHOW COLUMNS) can
        // only reach it through a value that has no business being in a
        // schema. Named rather than folded into TEXT so it is visible.
        DataType::Void => "void".into(),
        DataType::SmallInt => "SMALLINT".into(),
        DataType::Int => "INT".into(),
        DataType::BigInt => "BIGINT".into(),
        DataType::Float => "FLOAT".into(),
        DataType::Real => "REAL".into(),
        DataType::Text => "TEXT".into(),
        DataType::Name => "NAME".into(),
        DataType::Xid => "XID".into(),
        DataType::Tid => "TID".into(),
        DataType::Cid => "CID".into(),
        DataType::RegClass => "REGCLASS".into(),
        DataType::RegType => "REGTYPE".into(),
        DataType::RegProc => "REGPROC".into(),
        DataType::Reg(kind) => kind.type_name().to_ascii_uppercase(),
        DataType::PgNodeTree => "PG_NODE_TREE".into(),
        DataType::AnyArray => "ANYARRAY".into(),
        DataType::AclItemArray => "ACLITEM[]".into(),
        DataType::Char1Array => "\"char\"[]".into(),
        DataType::RegArray(e) => e.array_type_name().into(),
        DataType::Xid8 => "XID8".into(),
        DataType::Oid => "OID".into(),
        DataType::OidArray => "OID[]".into(),
        DataType::Int2Vector => "INT2VECTOR".into(),
        DataType::OidVector => "OIDVECTOR".into(),
        DataType::Varchar(n) => alloc::format!("VARCHAR({n})"),
        DataType::Char(n) => alloc::format!("CHAR({n})"),
        DataType::Bool => "BOOL".into(),
        DataType::Vector { dim, encoding } => match encoding {
            spg_storage::VecEncoding::F32 => alloc::format!("VECTOR({dim})"),
            spg_storage::VecEncoding::Sq8 => alloc::format!("VECTOR({dim}) USING SQ8"),
            spg_storage::VecEncoding::F16 => alloc::format!("VECTOR({dim}) USING HALF"),
        },
        DataType::Numeric { precision, scale } => {
            alloc::format!("NUMERIC({precision},{scale})")
        }
        DataType::Date => "DATE".into(),
        DataType::Timestamp => "TIMESTAMP".into(),
        DataType::Interval => "INTERVAL".into(),
        DataType::Json => "JSON".into(),
        DataType::Jsonb => "JSONB".into(),
        DataType::Timestamptz => "TIMESTAMPTZ".into(),
        DataType::Bytes => "BYTEA".into(),
        DataType::TextArray => "TEXT[]".into(),
        DataType::IntArray => "INT[]".into(),
        DataType::BigIntArray => "BIGINT[]".into(),
        DataType::TsVector => "TSVECTOR".into(),
        DataType::TsQuery => "TSQUERY".into(),
        DataType::Uuid => "UUID".into(),
        DataType::Time => "TIME".into(),
        DataType::Year => "YEAR".into(),
        DataType::TimeTz => "TIMETZ".into(),
        DataType::Money => "MONEY".into(),
        DataType::Range(k) => k.keyword().into(),
        DataType::Hstore => "HSTORE".into(),
        DataType::IntArray2D => "INT[][]".into(),
        DataType::BigIntArray2D => "BIGINT[][]".into(),
        DataType::TextArray2D => "TEXT[][]".into(),
        DataType::BoolArray2D => "BOOL[][]".into(),
        DataType::IntervalArray => "INTERVAL[]".into(),
        DataType::BoolArray => "BOOL[]".into(),
        DataType::SmallIntArray => "SMALLINT[]".into(),
        DataType::FloatArray => "FLOAT[]".into(),
        DataType::NumericArray => "NUMERIC[]".into(),
        DataType::DateArray => "DATE[]".into(),
        DataType::TimestampArray => "TIMESTAMP[]".into(),
        DataType::TimestamptzArray => "TIMESTAMPTZ[]".into(),
        DataType::UuidArray => "UUID[]".into(),
        DataType::JsonArray => "JSON[]".into(),
        DataType::JsonbArray => "JSONB[]".into(),
        DataType::BytesArray => "BYTEA[]".into(),
        DataType::VarcharArray => "VARCHAR[]".into(),
        DataType::CharArray => "CHAR[]".into(),
        DataType::RealArray => "REAL[]".into(),
        DataType::TimeArray => "TIME[]".into(),
        DataType::TimeTzArray => "TIMETZ[]".into(),
        DataType::InetArray => "INET[]".into(),
        DataType::XmlArray => "XML[]".into(),
        DataType::Point => "POINT".into(),
        DataType::Lseg => "LSEG".into(),
        DataType::Path => "PATH".into(),
        DataType::PgBox => "BOX".into(),
        DataType::Polygon => "POLYGON".into(),
        DataType::Line => "LINE".into(),
        DataType::Circle => "CIRCLE".into(),
        DataType::Inet => "INET".into(),
        DataType::Cidr => "CIDR".into(),
        DataType::Macaddr => "MACADDR".into(),
        DataType::Macaddr8 => "MACADDR8".into(),
        DataType::PgLsn => "PG_LSN".into(),
        DataType::Bit(_) => "BIT".into(),
        DataType::BitVarying(_) => "VARBIT".into(),
        DataType::Xml => "XML".into(),
        DataType::Char1 => "\"char\"".into(),
        DataType::MoneyArray => "MONEY[]".into(),
        DataType::Multirange(k) => match k {
            spg_storage::RangeKind::Int4 => "INT4MULTIRANGE".into(),
            spg_storage::RangeKind::Int8 => "INT8MULTIRANGE".into(),
            spg_storage::RangeKind::Num => "NUMMULTIRANGE".into(),
            spg_storage::RangeKind::Ts => "TSMULTIRANGE".into(),
            spg_storage::RangeKind::TsTz => "TSTZMULTIRANGE".into(),
            spg_storage::RangeKind::Date => "DATEMULTIRANGE".into(),
        },
    }
}

/// Case-insensitive MySQL LIKE for variable-name filtering: `%` any
/// sequence, `_` exactly one character, everything else literal.
fn mysql_like_ci(text: &str, pattern: &str) -> bool {
    fn rec(t: &[u8], p: &[u8]) -> bool {
        match p.first() {
            None => t.is_empty(),
            Some(b'%') => (0..=t.len()).any(|k| rec(&t[k..], &p[1..])),
            Some(b'_') => !t.is_empty() && rec(&t[1..], &p[1..]),
            Some(&c) => !t.is_empty() && t[0].eq_ignore_ascii_case(&c) && rec(&t[1..], &p[1..]),
        }
    }
    rec(text.as_bytes(), pattern.as_bytes())
}
