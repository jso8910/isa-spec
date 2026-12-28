//! ELF identification and the static relocations a compiler emits.
use std::{collections::HashSet, fmt};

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

/// `width` bits of the value starting at `value_low` go to `field_low`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bits {
    pub value_low: u8,
    pub field_low: u8,
    pub width: u8,
}

/// Edits one little-endian 32-bit word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Patch {
    /// Byte offset from the relocated place.
    pub offset: u32,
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
    /// The value must fit this many signed bits. `None` wraps to 32 bits.
    pub signed_bits: Option<u8>,
    /// The value must be a multiple of this.
    pub alignment: u32,
    pub patches: Vec<Patch>,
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

impl Relocation {
    /// Bytes the relocation may change.
    pub fn size(&self) -> usize {
        self.patches
            .iter()
            .map(|p| p.offset as usize + 4)
            .max()
            .unwrap_or(0)
    }

    /// Stores `value`, the result of [`Self::formula`], into `place`. Leaves
    /// `place` unchanged on error. Panics if it is shorter than
    /// [`Self::size`].
    pub fn apply(&self, value: i64, place: &mut [u8]) -> Result<(), RelocationError> {
        if let Some(bits) = self.signed_bits {
            let limit = 1i64 << (bits - 1);
            if !(-limit..limit).contains(&value) {
                return Err(RelocationError::OutOfRange);
            }
        }
        if value % i64::from(self.alignment) != 0 {
            return Err(RelocationError::Misaligned);
        }
        for patch in &self.patches {
            let value = value.wrapping_add(patch.rounding) as u64;
            let at = patch.offset as usize;
            let bytes: &mut [u8] = &mut place[at..at + 4];
            let mut word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            for bits in &patch.bits {
                let part = (value >> bits.value_low) as u32 & bits.mask();
                word = word & !(bits.mask() << bits.field_low) | part << bits.field_low;
            }
            bytes.copy_from_slice(&word.to_le_bytes());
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
            if !r.alignment.is_power_of_two() {
                return fail("the alignment is not a power of two");
            }
            if r.signed_bits.is_some_and(|b| !(1..=63).contains(&b)) {
                return fail("the range is invalid");
            }
            let mut offsets = HashSet::new();
            for patch in &r.patches {
                if patch.offset % 4 != 0 || !offsets.insert(patch.offset) {
                    return fail("patches overlap");
                }
                let mut used = 0;
                for bits in &patch.bits {
                    let fits = (1..=32).contains(&bits.width)
                        && bits.field_low + bits.width <= 32
                        && bits.value_low + bits.width <= 64;
                    if !fits {
                        return fail("a field lies outside its word or value");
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
