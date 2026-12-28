//! Application binary interfaces for instruction sets described by `isa-spec`.
//!
//! An [`Abi`] records the conventions that an ISA's instructions do not
//! determine: register roles, C type layout, argument passing and ELF
//! relocations. It is plain data, so generators and proofs share one source.
//!
//! Scope: targets that pass integers and aggregates in general-purpose
//! registers and grow the stack downwards. Byte order lives in
//! `isa_spec::machine::Machine`. Floating-point and vector registers,
//! thread-local storage, position-independent code, and the C++ rules for
//! non-trivial classes are not described.
pub mod call;
pub mod data;
pub mod elf;
pub mod registers;

use std::collections::HashSet;

use isa_spec::isa_specification::{ISA, StackDirection};

use crate::{
    call::CallingConvention,
    data::DataModel,
    elf::Elf,
    registers::{Preservation, Registers, ReturnAddress},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Abi {
    pub name: String,
    pub registers: Registers,
    pub data: DataModel,
    /// Alignment of the stack pointer, in bytes, at every call.
    pub stack_alignment: u32,
    pub call: CallingConvention,
    pub elf: Elf,
}

impl Abi {
    /// Bytes in a general-purpose register, which is also the pointer size.
    pub fn word_size(&self) -> u32 {
        self.data.pointer.size
    }

    /// Checks that the ABI is consistent and fits `isa`.
    ///
    /// Pass the base ISA. Control registers added by a core profile have no
    /// calling convention, so they would be reported as unclassified.
    pub fn validate(&self, isa: &ISA) -> Result<(), String> {
        let check = |ok: bool, problem: &str| {
            ok.then_some(())
                .ok_or_else(|| format!("{}: {problem}", self.name))
        };
        self.data.validate()?;
        self.registers.validate(isa)?;
        self.elf.validate()?;

        let word = self.word_size();
        if let ReturnAddress::Stack { offset } = self.registers.return_address {
            check(
                i64::from(offset) % i64::from(word) == 0,
                "the stack return address offset must be word aligned",
            )?;
        }
        check(
            self.stack_alignment.is_power_of_two() && self.stack_alignment >= word,
            "the stack alignment must be a power of two of at least one word",
        )?;
        check(
            isa.sp.direction == StackDirection::Downwards,
            "only stacks that grow downwards are supported",
        )?;

        let call = &self.call;
        check(
            call.max_stack_argument_alignment.is_power_of_two()
                && (word..=self.stack_alignment).contains(&call.max_stack_argument_alignment),
            "arguments cannot be aligned more strictly than the stack",
        )?;
        for list in [&call.arguments, &call.results] {
            check(!list.is_empty(), "a register list is empty")?;
            let unique: HashSet<_> = list.iter().collect();
            check(unique.len() == list.len(), "a register is listed twice")?;
            for &register in list {
                let role = self.registers.get(register);
                check(
                    role.is_some_and(|r| r.preservation == Preservation::Caller),
                    "argument and result registers must be caller-saved",
                )?;
                check(
                    u32::from(register.width) == word * 8,
                    "argument and result registers must hold one word",
                )?;
            }
        }
        check(
            call.red_zone.is_multiple_of(self.stack_alignment),
            "the red zone must be a multiple of the stack alignment",
        )?;
        let direct = call.max_direct_scalar.max(call.max_direct_aggregate);
        check(
            direct <= word * call.results.len() as u32,
            "a directly returned value must fit the result registers",
        )
    }
}
