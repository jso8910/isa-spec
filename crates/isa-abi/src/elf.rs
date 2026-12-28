//! ELF identification and the static relocations a compiler emits.
use std::{collections::HashSet, fmt};

use isa_spec::machine::Endianness;

/// Where a relocation's constant addend is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddendStorage {
    /// In the relocation record (`SHT_RELA`).
    Record,
    /// In the bits being relocated (`SHT_REL`).
    InPlace,
}

/// The value a relocation computes from the symbol S, addend A and place P.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Formula {
    /// S + A
    Absolute,
    /// S + A - P
    PcRelative,
    /// The value of the relocation at the address S. RISC-V's PC-relative low
    /// parts name the instruction holding the matching high part.
    SameAsHighPart,
}

/// Which byte order from `isa_spec::machine::Machine` a relocation uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteOrder {
    /// Uses `Machine::data_endianness`.
    Data,
    /// Uses `Machine::instruction_endianness`.
    Instruction,
}

/// Values accepted by a relocation before writing its bits.
///
/// The bit count for bounded variants must be in `1..=63`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// Any value; bits outside the patch fields are discarded.
    Wrapping,
    /// Two's-complement signed integer in `-2^(bits - 1) .. 2^(bits - 1)`.
    Signed(u8),
    /// Unsigned integer in `0 .. 2^bits`.
    Unsigned(u8),
    /// Signed or unsigned integer in `-2^(bits - 1) .. 2^bits`, as linkers
    /// allow for narrow data relocations.
    SignedOrUnsigned(u8),
}

/// `width` bits of the value starting at `value_low` go to `field_low`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bits {
    pub value_low: u8,
    pub field_low: u8,
    pub width: u8,
}

/// Edits one word of 1, 2 or 4 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Patch {
    /// Byte offset from the relocated place.
    pub offset: u32,
    pub size: u8,
    /// Added to the value first. High parts use it to cancel the sign
    /// extension of the low part.
    pub rounding: i64,
    pub bits: Vec<Bits>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relocation {
    pub name: String,
    pub number: u32,
    pub formula: Formula,
    pub byte_order: ByteOrder,
    pub range: Range,
    /// The value must be a multiple of this.
    pub alignment: u32,
    pub patches: Vec<Patch>,
    /// Assembly asks for this relocation with `operator(symbol)`, such as
    /// `%hi(symbol)`. Several may share an operator if they patch different
    /// instruction formats. Without one, the plain symbol selects it.
    pub operator: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elf {
    /// `e_machine`
    pub machine: u16,
    /// `e_flags`
    pub flags: u32,
    pub addends: AddendStorage,
    pub relocations: Vec<Relocation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelocationError {
    OutOfRange,
    Misaligned,
}

impl fmt::Display for RelocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OutOfRange => "the relocated value is out of range",
            Self::Misaligned => "the relocated value is misaligned",
        })
    }
}

impl std::error::Error for RelocationError {}

impl Range {
    fn contains(self, value: i64) -> bool {
        let value = i128::from(value);
        match self {
            Self::Wrapping => true,
            Self::Signed(bits) => {
                let limit = 1i128 << (bits - 1);
                (-limit..limit).contains(&value)
            }
            Self::Unsigned(bits) => (0..(1i128 << bits)).contains(&value),
            Self::SignedOrUnsigned(bits) => {
                (-(1i128 << (bits - 1))..(1i128 << bits)).contains(&value)
            }
        }
    }
}

impl Patch {
    /// A patch without rounding.
    pub fn new(offset: u32, size: u8, bits: Vec<Bits>) -> Self {
        Self {
            offset,
            size,
            rounding: 0,
            bits,
        }
    }
}

impl Relocation {
    /// A relocation that writes a full 1-, 2-, or 4-byte data field at offset 0.
    ///
    /// Narrow (1- and 2-byte) fields accept [`Range::SignedOrUnsigned`]; 4-byte
    /// fields wrap.
    pub fn data(name: impl Into<String>, number: u32, formula: Formula, size: u8) -> Self {
        let range = match size {
            1 | 2 => Range::SignedOrUnsigned(size * 8),
            4 => Range::Wrapping,
            _ => panic!("data relocation size must be 1, 2 or 4 bytes, got {size}"),
        };
        Self {
            name: name.into(),
            number,
            formula,
            byte_order: ByteOrder::Data,
            range,
            alignment: 1,
            patches: vec![Patch::new(0, size, vec![Bits::new(0, 0, size * 8)])],
            operator: None,
        }
    }

    pub fn operator(mut self, operator: &str) -> Self {
        self.operator = Some(operator.into());
        self
    }

    /// Bytes the relocation may change.
    pub fn size(&self) -> usize {
        self.patches
            .iter()
            .map(|p| p.offset as usize + usize::from(p.size))
            .max()
            .unwrap_or(0)
    }

    /// Stores `value`, the result of [`Self::formula`], into `place` using
    /// `endianness`. Leaves `place` unchanged on error. Panics if `place` is
    /// shorter than [`Self::size`].
    pub fn apply(
        &self,
        value: i64,
        endianness: Endianness,
        place: &mut [u8],
    ) -> Result<(), RelocationError> {
        if !self.range.contains(value) {
            return Err(RelocationError::OutOfRange);
        }
        if value % i64::from(self.alignment) != 0 {
            return Err(RelocationError::Misaligned);
        }
        for patch in &self.patches {
            let value = value.wrapping_add(patch.rounding) as u64;
            let at = patch.offset as usize;
            let bytes = &mut place[at..at + usize::from(patch.size)];
            // Work on the least significant byte first in either order.
            if endianness == Endianness::Big {
                bytes.reverse();
            }
            let mut word = 0;
            for &byte in bytes.iter().rev() {
                word = word << 8 | u32::from(byte);
            }
            for bits in &patch.bits {
                let part = (value >> bits.value_low) as u32 & bits.mask();
                word = word & !(bits.mask() << bits.field_low) | part << bits.field_low;
            }
            for (byte, new) in bytes.iter_mut().zip(word.to_le_bytes()) {
                *byte = new;
            }
            if endianness == Endianness::Big {
                bytes.reverse();
            }
        }
        Ok(())
    }
}

impl Bits {
    pub const fn new(value_low: u8, field_low: u8, width: u8) -> Self {
        Self {
            value_low,
            field_low,
            width,
        }
    }

    fn mask(self) -> u32 {
        u32::MAX >> (32 - u32::from(self.width))
    }
}

impl Elf {
    pub fn relocation(&self, name: &str) -> Option<&Relocation> {
        self.relocations.iter().find(|r| r.name == name)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        let (mut names, mut numbers) = (HashSet::new(), HashSet::new());
        for r in &self.relocations {
            let fail = |problem: &str| Err(format!("{}: {problem}", r.name));
            if !names.insert(&r.name) || !numbers.insert(r.number) {
                return fail("duplicate name or number");
            }
            if r.operator.as_ref().is_some_and(String::is_empty) {
                return fail("the operator is empty");
            }
            if !r.alignment.is_power_of_two() {
                return fail("the alignment is not a power of two");
            }
            match r.range {
                Range::Wrapping => {}
                Range::Signed(b) | Range::Unsigned(b) | Range::SignedOrUnsigned(b)
                    if (1..=63).contains(&b) => {}
                _ => return fail("the range is invalid"),
            }
            let mut ranges: Vec<(u32, u32)> = Vec::with_capacity(r.patches.len());
            for patch in &r.patches {
                if !matches!(patch.size, 1 | 2 | 4) {
                    return fail("a patch size must be 1, 2 or 4 bytes");
                }
                let Some(end) = patch.offset.checked_add(u32::from(patch.size)) else {
                    return fail("a patch offset overflows");
                };
                if ranges.iter().any(|&(s, e)| patch.offset < e && s < end) {
                    return fail("patches overlap");
                }
                ranges.push((patch.offset, end));
                let patch_bits = u32::from(patch.size) * 8;
                let mut used = 0u32;
                for bits in &patch.bits {
                    let fits = (1..=patch_bits).contains(&u32::from(bits.width))
                        && u32::from(bits.field_low) + u32::from(bits.width) <= patch_bits
                        && u32::from(bits.value_low) + u32::from(bits.width) <= 64;
                    if !fits {
                        return fail("a field lies outside its patch or value");
                    }
                    let field = bits.mask() << bits.field_low;
                    if used & field != 0 {
                        return fail("fields overlap");
                    }
                    used |= field;
                }
            }
        }
        Ok(())
    }
}
