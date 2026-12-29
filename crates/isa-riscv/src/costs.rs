//! Clock cycles on the Ibex core in its default configuration: two pipeline
//! stages, the "fast" multiplier, and no separate adder for branch targets.
//!
//! Source: `doc/03_reference/pipeline_details.rst`, "Multi- and Single-Cycle
//! Instructions", in <https://github.com/lowRISC/ibex>, revision `35c95d7`. An
//! instruction that stalls for X cycles takes X + 1. Memory answers at once.
use isa_spec::cost::{Cost, CostTable};

pub fn table() -> CostTable {
    CostTable::new("Ibex")
        // "Integer Computational": 0.
        .row(
            [
                "add", "addi", "and", "andi", "auipc", "lui", "or", "ori", "sll", "slli", "slt",
                "slti", "sltiu", "sltu", "sra", "srai", "srl", "srli", "sub", "xor", "xori",
            ],
            1,
        )
        // "Load/Store": at least 1.
        .row(["lb", "lbu", "lh", "lhu", "lw", "sb", "sh", "sw"], 2)
        // "Multiplication", fast: 2 for MUL and 3 for MULH.
        .row(["mul"], 3)
        .row(["mulh", "mulhsu", "mulhu"], 4)
        // "Division" and "Remainder": 37. A division by zero would stall for 1.
        .row(["div", "divu", "rem", "remu"], 38)
        // "Jump": at least 1.
        .row(["jal", "jalr"], 2)
        // "Branch (Taken)": at least 2. "Branch (Not-Taken)": 0.
        .row(
            ["beq", "bge", "bgeu", "blt", "bltu", "bne"],
            Cost::from(3).without_effect(1),
        )
        // `rtl/ibex_decoder.sv`, line 651: "FENCE is treated as a NOP".
        .row(["fence", "fence_tso"], 1)
}
