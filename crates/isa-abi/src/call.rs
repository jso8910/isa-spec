//! Where arguments and results live at a call.
//!
//! One algorithm covers the RISC-V integer convention, the Arm base standard,
//! and the OpenRISC 1000 and Lanai ABIs. They differ only in the fields of
//! [`CallingConvention`].
use isa_spec::isa_specification::ArchitecturalRegister;

use crate::{Abi, data::Layout};

/// When a doubleword-aligned argument must start in an even-numbered argument
/// register, counting from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvenRegister {
    Always,
    VariadicOnly,
    Never,
}

/// Integers narrower than a word are always widened by the side that supplies
/// the value, according to the signedness of their type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallingConvention {
    pub arguments: Vec<ArchitecturalRegister>,
    pub results: Vec<ArchitecturalRegister>,
    pub even_register: EvenRegister,
    /// Larger arguments are replaced by a pointer to a copy.
    pub by_reference_above: Option<u32>,
    /// Pass every non-empty aggregate argument by pointer, regardless of size.
    pub aggregates_by_reference: bool,
    /// Pass an aggregate argument by pointer if it does not fit in the registers
    /// that are left. The pointer goes on the stack, and so do all later
    /// arguments. A variadic aggregate always becomes a pointer, because the
    /// callee cannot know which registers were left. Has no effect with
    /// `aggregates_by_reference`.
    pub spilled_aggregates_by_reference: bool,
    /// Whether an argument may start in the last registers and continue on the
    /// stack. Otherwise it goes on the stack, and so do all later ones.
    pub split_arguments: bool,
    /// Whether variadic arguments go on the stack even while registers are free.
    pub variadic_on_stack: bool,
    pub max_stack_argument_alignment: u32,
    /// Largest scalar and aggregate results, in bytes, returned in registers.
    /// The caller passes the address for a larger one as a first argument.
    pub max_direct_scalar: u32,
    pub max_direct_aggregate: u32,
    /// Whether a function also returns that address, in the first result register.
    pub returns_result_address: bool,
    /// Bytes below the stack pointer that signal and exception handlers must
    /// not touch, so a leaf function can use them without a frame.
    pub red_zone: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An integer, pointer or software floating-point value.
    Scalar,
    /// A structure or union.
    Aggregate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: Kind,
    pub layout: Layout,
    /// Passed through `...`.
    pub variadic: bool,
}

impl Value {
    pub const fn scalar(layout: Layout) -> Self {
        Self {
            kind: Kind::Scalar,
            layout,
            variadic: false,
        }
    }

    pub const fn aggregate(layout: Layout) -> Self {
        Self {
            kind: Kind::Aggregate,
            layout,
            variadic: false,
        }
    }

    pub const fn variadic(self) -> Self {
        Self {
            variadic: true,
            ..self
        }
    }
}

/// Home of one word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    Register(ArchitecturalRegister),
    /// Byte offset from the stack pointer before the call. On entry to the
    /// callee, [`ReturnAddress::pushed_bytes`](crate::registers::ReturnAddress::pushed_bytes)
    /// come before it.
    Stack(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Passing {
    /// Successive words of the value, in the order they have in memory.
    /// Empty for a zero-sized value, which C ignores.
    Direct(Vec<Location>),
    /// The word holding a pointer to the value.
    Indirect(Location),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assignment {
    /// `None` for a function without a result.
    pub result: Option<Passing>,
    pub arguments: Vec<Passing>,
    /// Bytes of outgoing stack space, before rounding to the stack alignment.
    pub stack_size: u32,
}

/// Next free argument register and stack offset.
struct Cursor<'a> {
    abi: &'a Abi,
    register: usize,
    stack: u32,
}

impl Cursor<'_> {
    /// Places a value of `layout` into registers and/or the stack according to
    /// the calling convention rules.
    fn place(&mut self, layout: Layout, variadic: bool) -> Vec<Location> {
        let call = &self.abi.call;
        let word = self.abi.word_size();
        let align = layout.align.clamp(word, call.max_stack_argument_alignment);
        let count = layout.size.div_ceil(word) as usize;
        let mut words = Vec::with_capacity(count);
        if count == 0 {
            return words;
        }
        if !(variadic && call.variadic_on_stack) {
            let even = match call.even_register {
                EvenRegister::Always => true,
                EvenRegister::VariadicOnly => variadic,
                EvenRegister::Never => false,
            };
            if even && align > word {
                self.register = self.register.next_multiple_of(2);
            }
            let free = call.arguments.get(self.register..).unwrap_or_default();
            if call.split_arguments || count <= free.len() {
                let taken = &free[..count.min(free.len())];
                self.register += taken.len();
                words.extend(taken.iter().map(|&r| Location::Register(r)));
            } else {
                // Arguments that cannot be split exhaust the remaining
                // registers so later arguments stay ordered on the stack.
                self.register = call.arguments.len();
            }
        }
        if words.len() < count {
            self.stack = self.stack.next_multiple_of(align);
            while words.len() < count {
                words.push(Location::Stack(self.stack));
                self.stack += word;
            }
        }
        words
    }
}

impl Abi {
    /// Places the result and arguments of one call.
    ///
    /// Give named arguments first. Variadic values must already have C's
    /// default promotions applied.
    pub fn assign(&self, result: Option<Value>, arguments: &[Value]) -> Assignment {
        let word = Layout::natural(self.word_size());
        let mut cursor = Cursor {
            abi: self,
            register: 0,
            stack: 0,
        };
        let result = result.map(|value| {
            let limit = match value.kind {
                Kind::Scalar => self.call.max_direct_scalar,
                Kind::Aggregate => self.call.max_direct_aggregate,
            };
            if value.layout.size > limit {
                return Passing::Indirect(cursor.place(word, false)[0]);
            }
            let words = value.layout.size.div_ceil(word.size) as usize;
            let registers = self.call.results[..words].iter();
            Passing::Direct(registers.map(|&r| Location::Register(r)).collect())
        });
        let arguments = arguments
            .iter()
            .map(|value| {
                let call = &self.call;
                let size = value.layout.size;
                let is_large = call.by_reference_above.is_some_and(|limit| size > limit);
                let by_reference = match value.kind {
                    Kind::Aggregate if call.aggregates_by_reference => size > 0,
                    Kind::Aggregate if call.spilled_aggregates_by_reference && value.variadic => {
                        size > 0
                    }
                    Kind::Aggregate if call.spilled_aggregates_by_reference => {
                        let free = call.arguments.len().saturating_sub(cursor.register);
                        let spilled = size.div_ceil(word.size) as usize > free;
                        if spilled {
                            cursor.register = call.arguments.len();
                        }
                        spilled || is_large
                    }
                    _ => is_large,
                };
                if by_reference {
                    Passing::Indirect(cursor.place(word, value.variadic)[0])
                } else {
                    Passing::Direct(cursor.place(value.layout, value.variadic))
                }
            })
            .collect();
        Assignment {
            result,
            arguments,
            stack_size: cursor.stack,
        }
    }
}
