//! OpenRISC 1000 (ORBIS32, big-endian) encodings, effects, machine description
//! and ABI.
pub mod abi;
pub mod definitions;

use isa_spec::{
    machine::{Endianness, Machine},
    syntax::Syntax,
};

/// OpenRISC 1000 32-bit big-endian machine with one branch delay slot.
///
/// Alignment exceptions are the default architectural behavior for halfword
/// and word accesses (Manual 3.2.2, 7.1), so `strict_alignment` is true.
pub fn machine() -> Machine {
    Machine {
        name: "or1k".into(),
        isa: definitions::isa(),
        data_endianness: Endianness::Big,
        instruction_endianness: Endianness::Big,
        instruction_alignment: 4,
        pc_read_offset: 0,
        delay_slots: 1,
        delay_slot_exceptions: vec![],
        strict_alignment: true,
        syntax: Syntax::default(),
    }
}
