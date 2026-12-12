//! The type an aggregate's result column is described with before any row is
//! read, from the argument's own.

use spg_storage::{ColumnSchema, DataType, Value};

use super::AggSpec;

pub(super) fn infer_agg_type(
    spec: &AggSpec,
    schema_cols: &[ColumnSchema],
    cat: Option<&spg_storage::Catalog>,
) -> DataType {
    if let Some(u) = &spec.user {
        return u.result_type();
    }
    // v7.26 (round-20 C) — the argument's statically-derived shape
    // types MIN/MAX/SUM/array_agg properly; RowDescription used to
    // report TEXT for these, breaking every sqlx typed decode.
    let arg_ty = spec
        .arg
        .as_ref()
        .and_then(|a| crate::describe::describe_expr_in(a, schema_cols, cat))
        .map(|shape| shape.ty);
    // v7.33 (array_agg argmax) — `(array_agg(x ORDER BY y))[1]` yields the
    // ELEMENT type (x), not the array type.
    if spec.first_ordered {
        return arg_ty.unwrap_or(DataType::Text);
    }
    if crate::mysql_div_zero::active()
        && let Some(ty) = mysql_sum_avg(&spec.name, arg_ty)
    {
        return ty;
    }
    match spec.name.as_str() {
        "count" | "count_star" => DataType::BigInt,
        // v7.38 (read01, T4) — sum(int) → bigint, sum(bigint) → numeric (PG
        // widens to numeric to defend against i64 overflow), sum(float) → float.
        "sum" => match arg_ty {
            Some(DataType::Float) => DataType::Float,
            // pgvector's own, of no declared dimension
            Some(t @ DataType::Vector { .. }) => crate::eval::binop::vectors::any_dimension(t),
            Some(DataType::BigInt | DataType::Numeric { .. }) => DataType::Numeric {
                precision: 0,
                scale: 0,
            },
            // the sum keeps the argument's kind, as PostgreSQL's does
            Some(t @ (DataType::Real | DataType::Interval | DataType::Money)) => t,
            _ => DataType::BigInt,
        },
        // v7.38 (read01, T4) — avg over any integer / numeric input is NUMERIC
        // (PG); only avg(float8) stays double precision.
        "avg" => match arg_ty {
            Some(DataType::Float) => DataType::Float,
            // pgvector's own, of no declared dimension
            Some(t @ DataType::Vector { .. }) => crate::eval::binop::vectors::any_dimension(t),
            _ => DataType::Numeric {
                precision: 0,
                scale: 0,
            },
        },
        // v7.17.0 — string_agg returns TEXT. v7.39.2 — except over bytea,
        // where PG18's `string_agg(bytea, bytea)` returns BYTEA and the
        // finalize agrees.
        "string_agg" | "group_concat" | "xmlagg" => match arg_ty {
            Some(DataType::Bytes) => DataType::Bytes,
            _ => DataType::Text,
        },
        // the finalize's own rule, arrays stacking into one more dimension
        "array_agg" => match arg_ty {
            Some(DataType::IntArray) => DataType::IntArray2D,
            Some(DataType::BigIntArray) => DataType::BigIntArray2D,
            Some(DataType::BoolArray) => DataType::BoolArray2D,
            // another array is the same type, of one more dimension
            Some(t) if crate::conversions::array_element_type(t).is_some() => t,
            Some(DataType::Int) => DataType::IntArray,
            Some(DataType::SmallInt) => DataType::SmallIntArray,
            Some(DataType::BigInt) => DataType::BigIntArray,
            Some(DataType::Bool) => DataType::BoolArray,
            Some(DataType::Date) => DataType::DateArray,
            Some(DataType::Timestamp) => DataType::TimestampArray,
            Some(DataType::Timestamptz) => DataType::TimestamptzArray,
            Some(DataType::Uuid) => DataType::UuidArray,
            Some(DataType::Float) => DataType::FloatArray,
            Some(DataType::Real) => DataType::RealArray,
            Some(DataType::Time) => DataType::TimeArray,
            Some(DataType::TimeTz) => DataType::TimeTzArray,
            Some(DataType::Inet | DataType::Cidr) => DataType::InetArray,
            Some(DataType::Xml) => DataType::XmlArray,
            Some(DataType::Numeric { .. }) => DataType::NumericArray,
            Some(DataType::Bytes) => DataType::BytesArray,
            Some(DataType::Name) => DataType::ElemArray(spg_storage::ArrayElem::Name),
            // any other the element type's own array, text[] for one with none here
            elem => elem
                .and_then(crate::user_type_arrays::array_of)
                .unwrap_or(DataType::TextArray),
        },
        // v7.17.0 — boolean aggregates always return BOOL (nullable
        // — empty / all-NULL group → NULL).
        "bool_and" | "bool_or" => DataType::Bool,
        // v7.32 (round-29) — variance / stddev are floating point;
        // percentile_cont interpolates to float; the regression family
        // (except regr_count) is floating point.
        // v7.38 (read01, T4.3) — PG stddev / variance return NUMERIC.
        "std" | "stddev" | "stddev_samp" | "stddev_pop" | "variance" | "var_samp" | "var_pop" => {
            DataType::Numeric {
                precision: 0,
                scale: 0,
            }
        }
        "percentile_cont" | "covar_pop" | "covar_samp" | "corr" | "regr_avgx" | "regr_avgy"
        | "regr_slope" | "regr_intercept" | "regr_r2" | "regr_sxx" | "regr_syy" | "regr_sxy" => {
            DataType::Float
        }
        // v7.32 (round-29) — bitwise aggregates, regr_count, and the
        // integer hypothetical-set ranks return an integer.
        // v7.38 (read01, T4.4) — bit_and/or/xor return the INPUT integer type
        // (PG: bit_and(int) → integer, bit_and(bigint) → bigint).
        "bit_and" | "bit_or" | "bit_xor" => match arg_ty {
            Some(DataType::SmallInt) => DataType::SmallInt,
            Some(DataType::BigInt) => DataType::BigInt,
            _ => DataType::Int,
        },
        "regr_count" | "rank" | "dense_rank" => DataType::BigInt,
        // v7.32 (round-29) — hypothetical-set distribution functions.
        "percent_rank" | "cume_dist" => DataType::Float,
        // v7.32 (round-29) — JSON aggregates return JSON.
        "json_agg" | "jsonb_agg" | "json_object_agg" | "jsonb_object_agg" | "json_arrayagg"
        | "json_objectagg" => DataType::Json,
        "min" | "max" => arg_ty.map_or(DataType::Text, pg_unmodified),
        // min/max, percentile_disc, mode, and anything pass-through:
        // the argument's shape (for ordered-set aggs `spec.arg` is the
        // WITHIN GROUP value expression).
        _ => arg_ty.unwrap_or(DataType::Text),
    }
}

/// A PG aggregate's result is of the aggregate's declared type, which takes
/// no modifier: `max(numeric(5,2))` is `numeric`, `max(varchar(5))` is
/// `text` (PG has no `max(varchar)` or `max(name)`), `min(char(3))` is
/// `bpchar`, `max(cidr)` is `inet`.
/// MySQL's keeps the argument's.
pub(crate) fn pg_unmodified(ty: DataType) -> DataType {
    pg_unmodified_if(true, ty)
}

/// `ty`, unmodified when `aggregate` and not in MySQL.
pub(crate) fn pg_unmodified_if(aggregate: bool, ty: DataType) -> DataType {
    if !aggregate || crate::mysql_div_zero::active() {
        return ty;
    }
    match ty {
        DataType::Numeric { scale, .. } => DataType::Numeric {
            precision: 0,
            scale,
        },
        DataType::Varchar(_) | DataType::Name => DataType::Text,
        DataType::Cidr => DataType::Inet,
        DataType::Char(_) => DataType::Char(0),
        ty => ty,
    }
}

/// MySQL 9.7's types for `sum` and `avg` (measured): a sum of integers or
/// decimals is a DECIMAL of the argument's scale, an average one of four
/// more digits, and either over a float a DOUBLE.
fn mysql_sum_avg(name: &str, arg: Option<DataType>) -> Option<DataType> {
    // MySQL computes a deviation or a variance in DOUBLE, whatever it reads
    if matches!(
        name,
        "std" | "stddev" | "stddev_pop" | "stddev_samp" | "variance" | "var_pop" | "var_samp"
    ) {
        return Some(DataType::Float);
    }
    let scale = match arg? {
        DataType::SmallInt | DataType::Int | DataType::BigInt => 0,
        DataType::Numeric { scale, .. } => scale,
        DataType::Real | DataType::Float => {
            return matches!(name, "sum" | "avg").then_some(DataType::Float);
        }
        _ => return None,
    };
    let more = match name {
        "sum" => 0,
        "avg" => 4,
        _ => return None,
    };
    Some(DataType::Numeric {
        precision: 0,
        scale: scale.saturating_add(more),
    })
}

/// MySQL's AVG over a window, at four decimals more than its argument as
/// over a group (`avg(i) over ()` is 2.0000).
pub(crate) fn mysql_window_avg(
    name: &str,
    v: Value<'static>,
    arg_scale: u16,
    mysql: bool,
) -> Value<'static> {
    match v {
        Value::Numeric {
            scaled,
            scale,
            kind: spg_storage::NumericKind::Finite,
        } if mysql && name == "avg" => {
            let to = i16::try_from(arg_scale.saturating_add(4)).unwrap_or(i16::MAX);
            crate::numeric::numeric_rescale(scaled, scale, 0, to, "").unwrap_or(v)
        }
        v => v,
    }
}

/// A group key's type from its first value; a timestamp is a timestamptz
/// where the key is one, as a field of a composite column can be.
pub(super) fn zoned_key(
    ty: Option<DataType>,
    g: &spg_sql::ast::Expr,
    cols: &[ColumnSchema],
    cat: Option<&spg_storage::Catalog>,
) -> DataType {
    match ty {
        Some(DataType::Timestamp)
            if crate::describe::describe_expr_in(g, cols, cat)
                .is_some_and(|s| s.ty == DataType::Timestamptz) =>
        {
            DataType::Timestamptz
        }
        t => t.unwrap_or(DataType::Text),
    }
}
