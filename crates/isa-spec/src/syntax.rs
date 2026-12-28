//! Assembly syntax.
//!
//! One [`AsmForm`] is one instruction as an assembler sees it: a mnemonic with
//! a fixed operand list. A grouped [`Instruction`] is split by fixing fields,
//! for example an opcode field, to one value per form.
//!
//! Operand layouts are stated here, not derived, so that a consumer can check
//! them against the instruction's effects.
//!
//! [`Instruction`]: crate::isa_specification::Instruction
use crate::{bit::BitPattern, instruction_semantics::FieldName};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Syntax {
    /// Starts a comment that runs to the end of the line.
    pub comment: String,
    /// Written before every register name, such as `%`.
    pub register_prefix: String,
    /// Written before every immediate, such as `#`.
    pub immediate_prefix: String,
    pub forms: Vec<AsmForm>,
    pub aliases: Vec<Alias>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsmForm {
    /// Unique upper-case name, such as `ADDI`.
    pub name: String,
    /// The instruction and form in the ISA that this one specializes.
    pub instruction: String,
    pub form: String,
    /// Fields that select this form. A named field that is neither fixed nor
    /// used by an operand is an error.
    pub fixed: Vec<(FieldName, BitPattern)>,
    /// Text with `$name` or `${name}` for each operand, such as
    /// `lw $rd, $offset($base)`.
    pub text: String,
    pub operands: Vec<Operand>,
    /// Has an effect that the ISA does not describe, such as a memory barrier.
    pub side_effects: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operand {
    pub name: String,
    /// The value is the concatenation of these fields, most significant first,
    /// followed by `low_zeros` zero bits.
    pub fields: Vec<FieldName>,
    pub low_zeros: u8,
    pub kind: OperandKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperandKind {
    /// A register number.
    Register,
    /// A number, printed after the low zeros are included.
    Immediate { signed: bool },
    /// A signed distance from the instruction's own address plus `offset`.
    /// Assembly shows the target, usually a label.
    PcRelative { offset: i32 },
    /// The first field is a sign: 1 adds the rest and 0 subtracts it.
    SignMagnitude,
    /// The first field times `step` is a right rotation of the rest within 32
    /// bits. Assembly shows the rotated value.
    Rotated { step: u8 },
    /// Bit N selects register N.
    RegisterList,
    /// Each encoded value has its own text, such as a condition code. Text may
    /// be empty. Other values are not valid.
    Names(Vec<(u32, String)>),
}

/// Another spelling of a form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias {
    pub text: String,
    /// Name of an [`AsmForm`].
    pub target: String,
    /// One value for each operand of the target, in order.
    pub operands: Vec<AliasOperand>,
    /// Print this spelling when it applies.
    pub preferred: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AliasOperand {
    /// The alias operand with this name.
    Named(String),
    /// A fixed value, or a register number.
    Value(i64),
}
