//! Clock cycles on the OR1200, the original open core, with rotations turned on
//! (`OR1200_IMPL_ALU_ROTATE`). That is not its default. Without it, the core has
//! neither `l.ror` and `l.rori` nor `l.slli`, `l.srli` and `l.srai`, which share an
//! opcode with `l.rori` (`rtl/verilog/or1200_ctrl.v`, line 701).
//!
//! Source: OpenRISC 1200 IP Core Specification (preliminary draft), version 0.13,
//! `doc/openrisc1200_spec.pdf` in <https://github.com/openrisc/or1200>, revision
//! `83ac6b4`. The cache has the data, and the multiplier is the parallel one, which
//! is the default. An instruction in a delay slot counts on its own.
use isa_spec::cost::CostTable;

pub fn table() -> CostTable {
    CostTable::new("OR1200 with rotations turned on")
        // Table 3.2: "Arithmetic except Multiply/Divide", "Compare", "Logical",
        // "Rotate and Shift" and "Others" take 1.
        .row(
            [
                "l.add", "l.addc", "l.addi", "l.addic", "l.and", "l.andi", "l.cmov", "l.extbs",
                "l.extbz", "l.exths", "l.exthz", "l.extws", "l.extwz", "l.ff1", "l.fl1", "l.movhi",
                "l.or", "l.ori", "l.ror", "l.rori", "l.sll", "l.slli", "l.sra", "l.srai", "l.srl",
                "l.srli", "l.sub", "l.xor", "l.xori",
            ],
            1,
        )
        .row(
            [
                "l.sfeq", "l.sfeqi", "l.sfges", "l.sfgesi", "l.sfgeu", "l.sfgeui", "l.sfgts",
                "l.sfgtsi", "l.sfgtu", "l.sfgtui", "l.sfles", "l.sflesi", "l.sfleu", "l.sfleui",
                "l.sflts", "l.sfltsi", "l.sfltu", "l.sfltui", "l.sfne", "l.sfnei",
            ],
            1,
        )
        .row(["l.bf", "l.bnf", "l.j", "l.jal", "l.jalr", "l.jr"], 1)
        .row(["l.nop"], 1)
        // The OR1200 does not have it (`rtl/verilog/or1200_ctrl.v`). It costs the same
        // as other calculations.
        .row(["l.adrp"], 1)
        // Table 3.2: "Multiply" and "Divide".
        .row(["l.mul", "l.muli", "l.mulu"], 3)
        .row(["l.div", "l.divu"], 32)
        // Sections 3.2.4 and 3.3.1.
        .row(["l.lbs", "l.lbz", "l.lhs", "l.lhz", "l.lws", "l.lwz"], 2)
        .row(["l.sb", "l.sh", "l.sw"], 1)
}
