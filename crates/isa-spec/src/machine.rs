//! What a compiler, assembler or simulator needs beyond instruction effects.
use crate::{isa_specification::ISA, syntax::Syntax};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Endianness {
    Little,
    Big,
}

/// An [`ISA`] with the facts its effects do not state. The effects stay the
/// only source of behavior.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    /// Lower-case letters and digits. Names the generated target.
    pub name: String,
    pub isa: ISA,
    /// Byte order of loads and stores.
    pub data_endianness: Endianness,
    /// Byte order in which an instruction's bits are stored.
    pub instruction_endianness: Endianness,
    /// Instruction addresses are multiples of this many bytes.
    pub instruction_alignment: u32,
    /// Added to an instruction's own address when an effect reads the PC.
    pub pc_read_offset: u32,
    /// Instructions after a control transfer that run before it takes effect.
    pub delay_slots: u8,
    /// A load or store must be aligned to its own size.
    pub strict_alignment: bool,
    pub syntax: Syntax,
}
