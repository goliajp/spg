//! The MySQL type of a window function's column, as MySQL 9.7 sends it. A
//! value a window passes on (`lag`, `first_value`, `max ... over`) is held
//! one integer width up, as long as its column; `sum` and `avg` over a window
//! are DECIMALs as they are over a group; the counting and ranking functions
//! are NOT NULL BIGINTs, the ranks UNSIGNED; `percent_rank` and `cume_dist`
//! NOT NULL DOUBLEs; a deviation or a variance a DOUBLE.

use spg_sql::ast::{CallSyntax, ColumnName, Expr};
use spg_storage::ColumnSchema;

use crate::mysql_dec_type::Num;
use crate::mysql_int_type::Int;

/// Gives column `c`, the result of window function `e`, MySQL's type.
pub(crate) fn apply(
    e: &Expr,
    c: &mut ColumnSchema,
    int_col: &dyn Fn(&ColumnName) -> Option<Int>,
    num_col: &dyn Fn(&ColumnName) -> Option<Num>,
) {
    let Expr::WindowFunction { name, args, .. } = e else {
        return;
    };
    match name.to_ascii_lowercase().as_str() {
        "lag" | "lead" | "first_value" | "last_value" | "nth_value" | "max" | "min" => {
            let int = args
                .first()
                .and_then(|a| crate::mysql_int_type::of(a, int_col));
            if let Some(int) = int {
                crate::mysql_int_type::set(c, int.promoted());
            }
        }
        "sum" | "avg" => {
            let call = Expr::FunctionCall {
                name: name.clone(),
                args: args.clone(),
                syntax: CallSyntax::Written,
            };
            crate::mysql_dec_type::apply(&call, c, num_col);
        }
        "count" | "count_star" => {
            crate::mysql_int_type::set(c, Int::big(20, false));
            c.nullable = false;
        }
        "row_number" | "rank" | "dense_rank" | "ntile" => {
            crate::mysql_int_type::set(c, Int::big(21, true));
            c.nullable = false;
        }
        "percent_rank" | "cume_dist" => c.nullable = false,
        "std" | "stddev" | "stddev_pop" | "stddev_samp" | "variance" | "var_pop" | "var_samp" => {
            c.ty = spg_storage::DataType::Float;
            c.mysql_len = Some(23);
        }
        _ => {}
    }
}
