//! Sizes and alignments of C types.

/// Size and alignment in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: u32,
    pub align: u32,
}

impl Layout {
    /// A type aligned to its own size.
    pub const fn natural(size: u32) -> Self {
        Self { size, align: size }
    }
}

/// Floating-point types are included because C code can use them through
/// library calls on an integer-only target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataModel {
    pub char_signed: bool,
    pub short: Layout,
    pub int: Layout,
    pub long: Layout,
    pub long_long: Layout,
    pub pointer: Layout,
    pub float: Layout,
    pub double: Layout,
    pub long_double: Layout,
    pub wchar: Layout,
    pub wchar_signed: bool,
    /// Alignment of `max_align_t`.
    pub max_align: u32,
}

impl DataModel {
    pub(crate) fn validate(&self) -> Result<(), String> {
        for (name, layout) in [
            ("short", self.short),
            ("int", self.int),
            ("long", self.long),
            ("long long", self.long_long),
            ("pointer", self.pointer),
            ("float", self.float),
            ("double", self.double),
            ("long double", self.long_double),
            ("wchar_t", self.wchar),
        ] {
            let Layout { size, align } = layout;
            if !align.is_power_of_two() || size == 0 || size % align != 0 {
                return Err(format!("{name} has an invalid size or alignment"));
            }
            if align > self.max_align {
                return Err(format!("{name} is aligned more strictly than max_align_t"));
            }
        }
        Ok(())
    }
}
