//! Clock cycles on the ARM7TDMI.
//!
//! Source: ARM7TDMI Technical Reference Manual, ARM DDI 0210C, Table 6-23 on pages
//! 6-28 and 6-29. It counts sequential (S), non-sequential (N) and internal (I)
//! cycles. Without waiting for memory, each is one clock cycle.
use isa_spec::{
    cost::{CYCLES_WIDTH, Cost, CostTable, cycles},
    instruction_semantics::{
        Expr, add, and_expr, bool_const, constant, count_ones, extract, field_is, immediate_field,
        not_expr, read_register_field, select, unsigned_less_than, zero_extend,
    },
};

use crate::definitions::shifts_by_a_register;

/// `m` for a comparison that does not know the last factor. Not measured yet: until
/// then, it counts as 16 bits.
const MUL: u16 = 2;
const MLA: u16 = 2;
const UMULL: u16 = 2;
const UMLAL: u16 = 2;
const SMULL: u16 = 2;
const SMLAL: u16 = 2;

pub fn table() -> CostTable {
    let accumulates = || field_is("do_mul_accum", 1, 1);
    let is_signed = || field_is("is_unsigned_mul", 1, 1);
    let is_accumulating = |then, otherwise| select(accumulates(), cycles(then), cycles(otherwise));
    let registers = |more| {
        let count = count_ones(immediate_field("block_reglist"));
        add(zero_extend(count, CYCLES_WIDTH), cycles(more))
    };

    let table = CostTable::new("ARM7TDMI")
        // S
        .row(
            [
                "arithmetic_s0_reg_op2",
                "arithmetic_s0_imm_op2",
                "logical_s0_reg_op2",
                "logical_s0_imm_op2",
                "move_s0_reg_op2",
                "move_s0_imm_op2",
                "dproc_s1_reg_op2",
                "dproc_s1_imm_op2",
            ],
            1,
        )
        // S + I
        .row(shifts_by_a_register(), 2)
        // S + mI for `mul`, S + (m+1)I for `mla`
        .row(
            ["multiply_ops_mul"],
            Cost::from(is_accumulating(2, 1)).varying(
                factor_cycles("rs_addr", bool_const(true)),
                is_accumulating(MLA, MUL),
            ),
        )
        // S + (m+1)I for `umull` and `smull`, S + (m+2)I for `umlal` and `smlal`.
        // The last factor is in the field `rn_addr`.
        .row(
            ["multiply_ops_mull"],
            Cost::from(is_accumulating(3, 2)).varying(
                factor_cycles("rn_addr", is_signed()),
                select(
                    is_signed(),
                    is_accumulating(SMLAL, SMULL),
                    is_accumulating(UMLAL, UMULL),
                ),
            ),
        )
        // S + N + I
        .row(["load_ops", "hwtfr_load_ops"], 3)
        // 2N
        .row(["store_ops", "store_byte_ops", "hwtfr_store_ops"], 2)
        // nS + N + I
        .row(["block_load_ops"], registers(2))
        // (n-1)S + 2N
        .row(["block_store_ops"], registers(1))
        // S + 2N + I
        .row(["swap_ops"], 4)
        // 2S + N. `bx` is from section 6.4.
        .row(["branch_ops_b", "branch_ops_bx"], 3)
        // S + N more for any other instruction that writes the PC
        .row(["branch_ops_dproc"], 1 + 2)
        .row(["branch_ops_data_tfr"], 3 + 2)
        .row(["branch_ops_block_tfr"], registers(2 + 2));
    // S if the condition is false
    let rows = table.rows.into_iter();
    let rows = rows.map(|(names, cost)| (names, cost.without_effect(1)));
    CostTable {
        rows: rows.collect(),
        ..table
    }
}

/// `m` of a multiplication: how many bytes of the last factor count, from 1 to 4.
/// Zeros at its start do not, and neither do ones if it is signed (ARM7TDMI data
/// sheet, section 4.8.3).
fn factor_cycles(field: &str, is_signed: Expr) -> Expr {
    let factor = || read_register_field(field, 32);
    let is_negative = and_expr(is_signed, extract(factor(), 31, 31));
    let factor = select(is_negative, not_expr(factor()), factor());
    [1, 2, 3].into_iter().rfold(cycles(4), |more, bytes| {
        let limit = constant(1 << (8 * bytes), 32);
        let fits = unsigned_less_than(factor.clone(), limit);
        select(fits, cycles(bytes), more)
    })
}
