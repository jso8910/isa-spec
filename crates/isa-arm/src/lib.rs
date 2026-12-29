//! ARM7TDMI ARM-state encodings, effects and assembly syntax, core-defined
//! modes and traps, and the base procedure call standard.
use isa_spec::machine::{Endianness, Machine};

pub mod abi;
pub mod core_profile;
pub mod costs;
pub mod definitions;
pub mod syntax;

/// A little-endian ARM7TDMI in ARM state, as a target for compilers.
pub fn machine() -> Machine {
    Machine {
        name: "arm7tdmi".into(),
        isa: definitions::isa(),
        data_endianness: Endianness::Little,
        instruction_endianness: Endianness::Little,
        instruction_alignment: 4,
        // Manual 4.5.5. Effects add the 4 more that some instructions read.
        pc_read_offset: 8,
        delay_slots: 0,
        delay_slot_exceptions: vec![],
        // The core rotates a misaligned word and returns an unpredictable
        // halfword (manual 4.9.3 and 4.10.4). The effects describe aligned
        // accesses only.
        strict_alignment: true,
        syntax: syntax::syntax(),
        costs: vec![costs::table()],
    }
}
