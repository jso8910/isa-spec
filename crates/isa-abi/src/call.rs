//! Where arguments and results live at a call.
//!
//! One algorithm covers the RISC-V integer convention and the Arm base
//! standard. They differ only in the fields of [`CallingConvention`].
use isa_spec::isa_specification::ArchitecturalRegister;

use crate::{Abi, data::Layout};

/// When a doubleword-aligned argument must start in an even-numbered argument
/// register, counting from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvenRegister {
    Always,
    VariadicOnly,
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
    pub max_stack_argument_alignment: u32,
    /// Largest scalar and aggregate results, in bytes, returned in registers.
    /// The caller passes the address for a larger one as a first argument.
    pub max_direct_scalar: u32,
    pub max_direct_aggregate: u32,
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
    /// Byte offset from the stack pointer on entry to the callee.
    Stack(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Passing {
    /// Successive words of the value, lowest address or significance first.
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
    /// Rules C.3 to C.8 of the Arm standard, which RISC-V states in other
    /// words. A value that does not fit takes every free register and
    /// continues on the stack, so nothing reaches the stack while a register
    /// is free. That would change with separate floating-point registers.
    fn place(&mut self, layout: Layout, variadic: bool) -> Vec<Location> {
        let call = &self.abi.call;
        let word = self.abi.word_size();
        let align = layout.align.clamp(word, call.max_stack_argument_alignment);
        let even = call.even_register == EvenRegister::Always || variadic;
        if even && align > word {
            self.register = self.register.next_multiple_of(2);
        }
        let count = layout.size.div_ceil(word) as usize;
        let free = call.arguments.get(self.register..).unwrap_or_default();
        let taken = &free[..count.min(free.len())];
        self.register += taken.len();
        let mut words: Vec<_> = taken.iter().map(|&r| Location::Register(r)).collect();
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
                let limit = self.call.by_reference_above;
                if limit.is_some_and(|limit| value.layout.size > limit) {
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
