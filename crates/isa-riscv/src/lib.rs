//! RV32IM encodings, effects and assembly syntax, core-defined CSRs and traps,
//! and the ILP32 ABI.
use isa_spec::machine::{Endianness, Machine};

pub mod abi;
pub mod core_profile;
pub mod definitions;
pub mod syntax;

/// RV32IM as a target for compilers. `ecall` and `ebreak` are left out,
/// because their effect depends on the environment.
pub fn machine() -> Machine {
    Machine {
        name: "rv32im".into(),
        isa: definitions::isa(),
        data_endianness: Endianness::Little,
        instruction_endianness: Endianness::Little,
        instruction_alignment: 4,
        pc_read_offset: 0,
        delay_slots: 0,
        delay_slot_exceptions: vec![],
        // The manual leaves misaligned access to the environment. This assumes
        // that it works, as the effects in `definitions` do.
        strict_alignment: false,
        syntax: syntax::syntax(),
    }
}
