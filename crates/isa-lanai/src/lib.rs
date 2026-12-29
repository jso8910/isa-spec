//! Google Lanai 32-bit big-endian encodings, effects, assembly syntax,
//! machine description and ABI.
pub mod abi;
pub mod costs;
pub mod definitions;
pub mod syntax;

use isa_spec::machine::{Endianness, Machine};

/// Lanai 32-bit big-endian machine with condition codes, one delay slot on
/// branches and PC writes, and two delay slots on loads into the PC.
///
/// The manual ("General Information") states that hardware ignores the low
/// address bits of misaligned halfword and word accesses. A compiler must not
/// rely on that truncation, so `strict_alignment` is true.
pub fn machine() -> Machine {
    Machine {
        name: "lanai".into(),
        isa: definitions::isa(),
        data_endianness: Endianness::Big,
        instruction_endianness: Endianness::Big,
        instruction_alignment: 4,
        pc_read_offset: 0,
        delay_slots: 1,
        delay_slot_exceptions: ["rm", "rrm", "sls", "spls"]
            .iter()
            .flat_map(|group| [format!("{group}_load_pc"), format!("{group}_load_pc_wb")])
            .filter(|name| name != "sls_load_pc_wb")
            .map(|name| (name, 2))
            .collect(),
        strict_alignment: true,
        syntax: syntax::syntax(),
        costs: vec![costs::table()],
    }
}
