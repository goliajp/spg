//! `pg_opclass`, `pg_opfamily`, `pg_amop` and `pg_amproc`: PostgreSQL's
//! operator classes, families and their members as its catalogs hold them,
//! then the classes of the extensions SPG carries, each its own family.

use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use super::opclass_data::{AMOPS, AMPROCS, OPCLASSES, OPFAMILIES};

/// The classes SPG carries that PostgreSQL does not, with the synthetic oid
/// each takes: `(oid, access method oid, name)`.
fn extension_classes() -> impl Iterator<Item = (i64, i64, &'static str)> {
    let am_oid = |am: &str| -> i64 {
        match am {
            "btree" => 403,
            "hash" => 405,
            "gist" => 783,
            "gin" => 2742,
            "spgist" => 4000,
            "brin" => 3580,
            // pgvector's access methods carry extension-local oids in PG; a
            // stable synthetic pair keeps the joins consistent
            "hnsw" => 20403,
            "ivfflat" => 20404,
            _ => 0,
        }
    };
    (crate::opclass::all_opclasses().enumerate())
        .filter(|(_, (am, name))| super::pg_opclass_oid(am, name).is_none())
        .map(move |(i, (am, name))| (20000 + i as i64, am_oid(am), name))
}

pub(crate) fn synth_pg_opclass(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("opcmethod", DataType::Oid, false),
        ColumnSchema::new("opcname", DataType::Name, false),
        ColumnSchema::new("opcnamespace", DataType::Oid, false),
        ColumnSchema::new("opcowner", DataType::Oid, false),
        ColumnSchema::new("opcfamily", DataType::Oid, false),
        ColumnSchema::new("opcintype", DataType::Oid, false),
        ColumnSchema::new("opcdefault", DataType::Bool, false),
        ColumnSchema::new("opckeytype", DataType::Oid, false),
    ];
    let row = |oid, am, name: &str, family, intype, default, keytype| {
        Row::new(alloc::vec![
            Value::BigInt(oid),
            Value::BigInt(am),
            Value::text(name),
            Value::BigInt(11),
            Value::BigInt(10),
            Value::BigInt(family),
            Value::BigInt(intype),
            Value::Bool(default),
            Value::BigInt(keytype),
        ])
    };
    let mut rows: Vec<Row<'static>> = (OPCLASSES.iter())
        .map(|&(oid, am, name, family, intype, default, keytype)| {
            row(oid, am, name, family, intype, default, keytype)
        })
        .collect();
    rows.extend(extension_classes().map(|(oid, am, name)| row(oid, am, name, oid, 0, false, 0)));
    (schema, rows)
}

pub(crate) fn synth_pg_opfamily(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("opfmethod", DataType::Oid, false),
        ColumnSchema::new("opfname", DataType::Name, false),
        ColumnSchema::new("opfnamespace", DataType::Oid, false),
        ColumnSchema::new("opfowner", DataType::Oid, false),
    ];
    let row = |oid, am, name: &str| {
        Row::new(alloc::vec![
            Value::BigInt(oid),
            Value::BigInt(am),
            Value::text(name),
            Value::BigInt(11),
            Value::BigInt(10),
        ])
    };
    let mut rows: Vec<Row<'static>> = OPFAMILIES
        .iter()
        .map(|&(oid, am, name)| row(oid, am, name))
        .collect();
    rows.extend(extension_classes().map(|(oid, am, name)| row(oid, am, name)));
    (schema, rows)
}

pub(crate) fn synth_pg_amop(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("amopfamily", DataType::Oid, false),
        ColumnSchema::new("amoplefttype", DataType::Oid, false),
        ColumnSchema::new("amoprighttype", DataType::Oid, false),
        ColumnSchema::new("amopstrategy", DataType::SmallInt, false),
        ColumnSchema::new("amoppurpose", DataType::Char1, false),
        ColumnSchema::new("amopopr", DataType::Oid, false),
        ColumnSchema::new("amopmethod", DataType::Oid, false),
        ColumnSchema::new("amopsortfamily", DataType::Oid, false),
    ];
    let rows = (AMOPS.iter())
        .map(
            |&(oid, family, left, right, strategy, purpose, opr, am, sort)| {
                Row::new(alloc::vec![
                    Value::BigInt(oid),
                    Value::BigInt(family),
                    Value::BigInt(left),
                    Value::BigInt(right),
                    Value::SmallInt(strategy),
                    Value::Char1(purpose),
                    Value::BigInt(opr),
                    Value::BigInt(am),
                    Value::BigInt(sort),
                ])
            },
        )
        .collect();
    (schema, rows)
}

pub(crate) fn synth_pg_amproc(_cat: &Catalog) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let schema = alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("amprocfamily", DataType::Oid, false),
        ColumnSchema::new("amproclefttype", DataType::Oid, false),
        ColumnSchema::new("amprocrighttype", DataType::Oid, false),
        ColumnSchema::new("amprocnum", DataType::SmallInt, false),
        ColumnSchema::new("amproc", DataType::RegProc, false),
    ];
    let rows = (AMPROCS.iter())
        .map(|&(oid, family, left, right, num, proc, shown)| {
            Row::new(alloc::vec![
                Value::BigInt(oid),
                Value::BigInt(family),
                Value::BigInt(left),
                Value::BigInt(right),
                Value::SmallInt(num),
                Value::RegProc(proc, shown.into()),
            ])
        })
        .collect();
    (schema, rows)
}
