//! What a compiler, assembler or simulator needs beyond instruction effects.
use std::collections::{BTreeSet, HashSet};

use crate::{
    bit::{Bit, BitPattern, common_pattern, show},
    cost::CostTable,
    isa_specification::{
        DecodeIndex, DecodedInstruction, ISA, Instruction, InstructionForm, Predicate,
    },
    semantic_matching::bit_mask,
    syntax::Syntax,
};
use thiserror::Error;

/// Longest instruction that [`Machine::validate`] accepts.
const MAX_INSTRUCTION_BITS: usize = 64;
/// Most delay slots that [`Machine::validate`] accepts.
const MAX_DELAY_SLOTS: u8 = 2;

/// The order in which the bytes of a value are stored.
///
/// [`Self::byte_position`] is the only definition of byte order. The evaluator,
/// the Z3 model and the instruction conversions all use it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Endianness {
    #[default]
    Little,
    Big,
}

impl Endianness {
    /// Significance of the byte at address offset `offset` in a value of
    /// `bytes` bytes, where 0 is the lowest 8 bits. The mapping is its own
    /// inverse, so it also gives the offset of a byte from its significance.
    pub fn byte_position(self, offset: usize, bytes: usize) -> usize {
        match self {
            Self::Little => offset,
            Self::Big => bytes - 1 - offset,
        }
    }

    /// Reorders whole bytes between a most-significant-first bit list and the
    /// order in which they are stored. This is its own inverse.
    fn swap_stored_order(self, bits: &[Bit]) -> Vec<Bit> {
        let bytes = bits.len() / 8;
        (0..bytes)
            .flat_map(|offset| {
                let end = bits.len() - 8 * self.byte_position(offset, bytes);
                &bits[end - 8..end]
            })
            .copied()
            .collect()
    }

    /// Bits of an instruction stored as `bytes`, most significant first, as
    /// [`ISA::decode`] expects. Any number of bytes is accepted.
    pub fn bits_from_bytes(self, bytes: &[u8]) -> Vec<Bit> {
        let stored: Vec<_> = bytes
            .iter()
            .flat_map(|&byte| word_to_bits(byte.into(), 8))
            .collect();
        self.swap_stored_order(&stored)
    }

    /// Inverse of [`Self::bits_from_bytes`]. Fails if a bit is variable or the
    /// bits do not fill whole bytes.
    pub fn bytes_from_bits(self, bits: &[Bit]) -> Result<Vec<u8>, String> {
        if !bits.len().is_multiple_of(8) {
            return Err(format!("{} bits are not whole bytes", bits.len()));
        }
        if !bits.iter().all(Bit::is_concrete) {
            return Err(format!("{} has bits without a value", show(bits)));
        }
        Ok(self
            .swap_stored_order(bits)
            .chunks(8)
            .map(|byte| BitPattern::new(byte.to_vec()).to_int() as u8)
            .collect())
    }
}

/// The low `width` bits of `word`, most significant first.
/// [`BitPattern::to_int`] is the inverse.
pub fn word_to_bits(word: u128, width: usize) -> Vec<Bit> {
    (0..width)
        .rev()
        .map(|bit| {
            if word >> bit & 1 == 1 {
                Bit::High
            } else {
                Bit::Low
            }
        })
        .collect()
}

/// An [`ISA`] with the facts its effects do not state. The effects stay the
/// only source of behavior. `docs/evaluator.md` defines how they combine.
#[derive(Clone, Debug)]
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
    /// ISA instructions whose control transfers have another number of slots.
    /// An encoding that is not a control transfer has none in any case.
    pub delay_slot_exceptions: Vec<(String, u8)>,
    /// A load or store must be aligned to its own size.
    pub strict_alignment: bool,
    pub syntax: Syntax,
    /// The costs of the instructions, one table for each processor. The first one
    /// counts. Without a table, every instruction takes one cycle.
    pub costs: Vec<CostTable>,
}

impl Machine {
    /// Checks every fact that does not involve the assembly syntax, and that no
    /// bytes can be decoded in two ways.
    ///
    /// Encodings are compared as they are stored. Two instructions of one size
    /// must not match the same bytes, and a shorter one must not match the first
    /// bytes of a longer one. A second name for a special case belongs in
    /// [`Syntax::aliases`], not in the ISA.
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.as_str();
        if !name.starts_with(|first: char| first.is_ascii_lowercase())
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        {
            return Err(format!(
                "machine name {name:?} must be lower-case letters and digits, starting with a letter"
            ));
        }
        self.check_delay_slots()?;
        let alignment = self.instruction_alignment;
        if !alignment.is_power_of_two() {
            return Err(format!(
                "instruction alignment {alignment} is not a power of two"
            ));
        }
        for size in self.instruction_sizes()? {
            if !size.is_multiple_of(alignment as usize) {
                return Err(format!(
                    "{size}-byte instructions cannot all be aligned to {alignment} bytes"
                ));
            }
        }
        self.check_registers()?;
        check_unique(
            "instruction name",
            self.isa.instructions.iter().map(|i| i.name.as_str()),
        )?;
        for instruction in &self.isa.instructions {
            check_unique(
                &format!("form name in instruction {}", instruction.name),
                instruction.forms.iter().map(|form| form.name.as_str()),
            )?;
            for form in &instruction.forms {
                let form_name = describe(instruction, form);
                for field in &form.fields {
                    check_no_test_bits(&field.pattern)
                        .map_err(|problem| format!("a field of {form_name} {problem}"))?;
                }
                check_condition(form, &form.when)
                    .map_err(|problem| format!("condition of {form_name} {problem}"))?;
                if form
                    .undefined
                    .iter()
                    .any(|case| case.reason.trim().is_empty())
                {
                    return Err(format!("an undefined case of {form_name} has no reason"));
                }
            }
        }
        check_unique(
            "table of costs for the processor",
            self.costs.iter().map(|table| table.processor.as_str()),
        )?;
        for table in &self.costs {
            let processor = &table.processor;
            table
                .check(&self.isa)
                .map_err(|problem| format!("costs of {processor}: {problem}"))?;
        }
        self.check_overlaps()
    }

    /// A decoder for stored instructions. It fails if an instruction is not a
    /// whole number of bytes or is longer than 64 bits. Only [`Self::validate`]
    /// finds instructions of the same size that overlap.
    pub fn decoder(&self) -> Result<InstructionDecoder<'_>, String> {
        Ok(InstructionDecoder {
            endianness: self.instruction_endianness,
            sizes: self.instruction_sizes()?.into_iter().collect(),
            index: self.isa.decode_index(),
        })
    }

    /// The instruction sizes that the ISA has, in bytes.
    fn instruction_sizes(&self) -> Result<BTreeSet<usize>, String> {
        let mut sizes = BTreeSet::new();
        for instruction in &self.isa.instructions {
            let (name, width) = (&instruction.name, instruction.width);
            if width == 0 || !width.is_multiple_of(8) || width > MAX_INSTRUCTION_BITS {
                return Err(format!(
                    "instruction {name} has {width} bits, but only whole bytes up to {MAX_INSTRUCTION_BITS} bits are supported"
                ));
            }
            if let Some(form) = instruction.forms.iter().find(|f| f.width() != width) {
                return Err(format!(
                    "{} has {} bits instead of {width}",
                    describe(instruction, form),
                    form.width()
                ));
            }
            sizes.insert(width / 8);
        }
        Ok(sizes)
    }

    fn check_delay_slots(&self) -> Result<(), String> {
        let exceptions = &self.delay_slot_exceptions;
        for (name, _) in exceptions {
            if !self.isa.instructions.iter().any(|i| i.name == *name) {
                return Err(format!(
                    "delay slot exception for unknown instruction {name}"
                ));
            }
        }
        check_unique(
            "delay slot exception for instruction",
            exceptions.iter().map(|(name, _)| name),
        )?;
        let counts = exceptions.iter().map(|(_, slots)| *slots);
        match counts.chain([self.delay_slots]).max() {
            Some(slots) if slots > MAX_DELAY_SLOTS => Err(format!(
                "{slots} delay slots are not supported, only up to {MAX_DELAY_SLOTS}"
            )),
            _ => Ok(()),
        }
    }

    /// Slots after `instruction` if it is encoded as a control transfer.
    /// `PreparedInstruction::delay_slots` answers for a decoded instruction.
    pub(crate) fn transfer_slots(&self, instruction: &str) -> u8 {
        self.delay_slot_exceptions
            .iter()
            .find(|(name, _)| name == instruction)
            .map_or(self.delay_slots, |(_, slots)| *slots)
    }

    /// The SP must be listed. The PC may be listed, as when it is also a general
    /// register, or stand apart, but then its identifier must be its own.
    fn check_registers(&self) -> Result<(), String> {
        let ISA {
            registers, sp, pc, ..
        } = &self.isa;
        if !registers.contains(&sp.register) {
            return Err(format!(
                "stack pointer {:?} is not a register of the ISA",
                sp.register
            ));
        }
        let separate_pc = (!registers.contains(pc)).then_some(pc);
        let all = registers.iter().chain(separate_pc);
        for register in all.clone() {
            let widths = [register.identifier_width, register.width];
            // A selector that does not fit would name another register.
            if widths.iter().any(|width| !(1..=128).contains(width))
                || u128::from(register.identifier) & !bit_mask(widths[0].into()) != 0
            {
                return Err(format!(
                    "{register:?} has an identifier or width that does not fit"
                ));
            }
        }
        check_unique("register identifier", all.map(|r| r.identifier))
    }

    /// Compares every pair of forms. Reports the first overlap in definition
    /// order, so the message does not change between runs.
    fn check_overlaps(&self) -> Result<(), String> {
        let order = self.instruction_endianness;
        // The part of a stored pattern in which the fields of `form`, whose bytes
        // come first, differ if they must.
        let keep_different = |form: &InstructionForm, stored: Vec<Bit>| {
            let (own, rest) = stored.split_at(form.width());
            let kept = form.keep_fields_different(vec![order.swap_stored_order(own)]);
            let kept = kept.iter().map(|own| order.swap_stored_order(own));
            kept.map(|own| [&own, rest].concat()).collect::<Vec<_>>()
        };
        // The bits that all patterns of a form have. Most forms already differ in
        // these, and comparing all pairs of patterns takes long.
        let shared_bits = |patterns: &[Vec<Bit>]| {
            let mut patterns = patterns.iter().cloned();
            let first = patterns.next().unwrap_or_default();
            patterns.fold(first, |shared, pattern| {
                let pairs = shared.into_iter().zip(pattern);
                let same = pairs.map(|(a, b)| if a == b { a } else { Bit::Var });
                same.collect()
            })
        };
        let mut earlier: Vec<(&Instruction, &InstructionForm, Vec<Vec<Bit>>, Vec<Bit>)> =
            Vec::new();
        for instruction in &self.isa.instructions {
            for form in &instruction.forms {
                let stored: Vec<_> = form
                    .incomplete_patterns()
                    .iter()
                    .map(|bits| order.swap_stored_order(bits))
                    .collect();
                let shared = shared_bits(&stored);
                for (other_instruction, other_form, others, others_share) in &earlier {
                    if common_pattern(others_share, &shared).is_none() {
                        continue;
                    }
                    let mut pairs = others
                        .iter()
                        .flat_map(|a| stored.iter().map(move |b| (a, b)));
                    let Some(common) = pairs.find_map(|(a, b)| {
                        let kept = keep_different(other_form, common_pattern(a, b)?);
                        let mut kept = kept.into_iter().flat_map(|p| keep_different(form, p));
                        kept.next()
                    }) else {
                        continue;
                    };
                    let sizes = if form.width() == other_form.width() {
                        String::new()
                    } else {
                        format!(
                            " ({} and {} bits, one a prefix of the other)",
                            other_form.width(),
                            form.width()
                        )
                    };
                    return Err(format!(
                        "{} and {} overlap{sizes}: both match {}",
                        describe(other_instruction, other_form),
                        describe(instruction, form),
                        show(&order.swap_stored_order(&common))
                    ));
                }
                earlier.push((instruction, form, stored, shared));
            }
        }
        Ok(())
    }
}

fn describe(instruction: &Instruction, form: &InstructionForm) -> String {
    format!("instruction {} form {}", instruction.name, form.name)
}

fn check_unique<T: std::hash::Hash + Eq + std::fmt::Display>(
    what: &str,
    values: impl IntoIterator<Item = T>,
) -> Result<(), String> {
    let mut seen = HashSet::new();
    for value in values {
        if seen.contains(&value) {
            return Err(format!("duplicate {what} {value}"));
        }
        seen.insert(value);
    }
    Ok(())
}

/// `Bit::Test` belongs to symbolic simulation. Decoding accepts any value for
/// it, but `constrain_variable_bits` does not, so an overlap could be missed.
fn check_no_test_bits(pattern: &BitPattern) -> Result<(), String> {
    if pattern.bits.contains(&Bit::Test) {
        return Err("contains a test bit".into());
    }
    Ok(())
}

/// Rejects conditions on which decoding and [`InstructionForm::incomplete_patterns`]
/// could disagree: they must name one field or bit that exists, and compare it with
/// values of its own width, or with other fields of that width.
fn check_condition(form: &InstructionForm, condition: &Predicate) -> Result<(), String> {
    let field = |name: &str| {
        let fields: Vec<_> = form
            .fields
            .iter()
            .filter(|field| field.name.as_deref() == Some(name))
            .collect();
        match fields[..] {
            [field] => Ok(field),
            _ => Err(format!(
                "needs one field named {name}, not {}",
                fields.len()
            )),
        }
    };
    let check_values = |name: &str, values: &[BitPattern]| {
        let field = field(name)?;
        match values.iter().find(|value| value.len() != field.width()) {
            Some(value) => Err(format!(
                "compares the {}-bit field {name} with {}",
                field.width(),
                show(&value.bits)
            )),
            None => Ok(()),
        }
    };
    match condition {
        Predicate::Always | Predicate::Never => Ok(()),
        Predicate::And(inner) => inner.iter().try_for_each(|c| check_condition(form, c)),
        Predicate::BitEq { index, value } => {
            if *index < form.width() && value.is_concrete() {
                Ok(())
            } else {
                Err(format!("compares bit {index} with {}", show(&[*value])))
            }
        }
        // `FieldEq` compares exactly, so a variable bit would never match.
        Predicate::FieldEq { field_name, value } => {
            if !value.bits.iter().all(Bit::is_concrete) {
                return Err(format!(
                    "requires {field_name} to equal {}, which has bits without a value",
                    show(&value.bits)
                ));
            }
            check_values(field_name, std::slice::from_ref(value))
        }
        Predicate::FieldIn { field_name, values } => {
            values.iter().try_for_each(check_no_test_bits)?;
            check_values(field_name, values)
        }
        Predicate::FieldsDiffer { field_names } => {
            if field_names.len() < 2 {
                return Err("needs at least two fields that differ".into());
            }
            check_unique("field that must differ:", field_names)?;
            let first = field(&field_names[0])?;
            for name in &field_names[1..] {
                let (want, got) = (first.width(), field(name)?.width());
                if want != got {
                    let first = &field_names[0];
                    return Err(format!(
                        "compares the {want}-bit field {first} with the {got}-bit field {name}"
                    ));
                }
            }
            Ok(())
        }
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("no instruction matches the bytes {bytes:02x?}")]
    Undefined { bytes: Vec<u8> },
    /// Two instructions of different sizes match.
    #[error("both {first} and the longer {second} match")]
    Ambiguous { first: String, second: String },
}

/// Decodes stored instructions of any size that the ISA has.
/// Built by [`Machine::decoder`].
#[derive(Clone, Debug)]
pub struct InstructionDecoder<'a> {
    endianness: Endianness,
    /// In bytes, ascending.
    sizes: Vec<usize>,
    index: DecodeIndex<'a>,
}

impl InstructionDecoder<'_> {
    /// Size of the longest instruction in bytes.
    pub fn max_bytes(&self) -> usize {
        self.sizes.last().copied().unwrap_or(0)
    }

    /// Decodes the instruction at the start of `bytes`. Later bytes are ignored,
    /// and sizes longer than `bytes` are not tried. The instruction has
    /// `bits.len() / 8` bytes.
    pub fn decode(&self, bytes: &[u8]) -> Result<DecodedInstruction, DecodeError> {
        let mut found: Option<DecodedInstruction> = None;
        for stored in self.sizes.iter().map_while(|&size| bytes.get(..size)) {
            let bits = self.endianness.bits_from_bytes(stored);
            let Some(decoded) = self.index.decode(&bits) else {
                continue;
            };
            if let Some(first) = found {
                return Err(DecodeError::Ambiguous {
                    first: first.name,
                    second: decoded.name,
                });
            }
            found = Some(decoded);
        }
        found.ok_or_else(|| DecodeError::Undefined {
            bytes: bytes[..bytes.len().min(self.max_bytes())].to_vec(),
        })
    }
}
