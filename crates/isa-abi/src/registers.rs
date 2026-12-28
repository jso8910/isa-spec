//! Register names and roles.
use std::collections::HashSet;

use isa_spec::isa_specification::{ArchitecturalRegister, ISA};

/// Who keeps a register's value across a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preservation {
    /// Never allocated: fixed-purpose registers such as the stack pointer.
    Reserved,
    /// A call may change it.
    Caller,
    /// A function must restore it before returning.
    Callee,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisterRole {
    pub register: ArchitecturalRegister,
    /// Name printed in assembly.
    pub name: String,
    /// Other names the assembler accepts.
    pub aliases: Vec<String>,
    pub preservation: Preservation,
}

/// Where the return address is on entry to a callee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnAddress {
    /// In a caller-saved register, since a call overwrites it. A function
    /// that makes calls must save it to return.
    Register(ArchitecturalRegister),
    /// In memory at `offset` bytes from the stack pointer on entry. If that is
    /// not below the stack pointer, the call pushed it and the return pops it.
    Stack { offset: i32 },
}

/// Roles of every register in the base ISA, including condition flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registers {
    pub roles: Vec<RegisterRole>,
    pub stack_pointer: ArchitecturalRegister,
    /// Where the return address is on entry to a callee.
    pub return_address: ReturnAddress,
    /// Used only by functions that need one.
    pub frame_pointer: ArchitecturalRegister,
    /// Always reads as zero and ignores writes, if the ISA has one.
    pub zero: Option<ArchitecturalRegister>,
}

impl Registers {
    pub fn get(&self, register: ArchitecturalRegister) -> Option<&RegisterRole> {
        self.roles.iter().find(|r| r.register == register)
    }

    /// Finds a register by its name or an alias.
    pub fn named(&self, name: &str) -> Option<&RegisterRole> {
        self.roles
            .iter()
            .find(|r| r.name == name || r.aliases.iter().any(|a| a == name))
    }

    pub fn with(&self, preservation: Preservation) -> impl Iterator<Item = &RegisterRole> {
        self.roles
            .iter()
            .filter(move |r| r.preservation == preservation)
    }

    pub(crate) fn validate(&self, isa: &ISA) -> Result<(), String> {
        let (mut names, mut seen) = (HashSet::new(), HashSet::new());
        for role in &self.roles {
            if !isa.registers.contains(&role.register) {
                return Err(format!("{} is not a register of the ISA", role.name));
            }
            if !seen.insert(role.register) {
                return Err(format!("{} has two roles", role.name));
            }
            for name in role.aliases.iter().chain([&role.name]) {
                if !names.insert(name) {
                    return Err(format!("two registers are named {name}"));
                }
            }
        }
        if let Some(missing) = isa.registers.iter().find(|r| !seen.contains(r)) {
            return Err(format!("register {} has no role", missing.identifier));
        }
        if self.stack_pointer != isa.sp.register {
            return Err("the ABI and ISA disagree on the stack pointer".into());
        }
        let expect = |register, preservation, what: &str| match self.get(register) {
            Some(role) if role.preservation == preservation => Ok(()),
            _ => Err(format!("the {what} must be {preservation:?}")),
        };
        expect(self.stack_pointer, Preservation::Reserved, "stack pointer")?;
        if let ReturnAddress::Register(ra) = self.return_address {
            expect(ra, Preservation::Caller, "return address")?;
        }
        expect(self.frame_pointer, Preservation::Callee, "frame pointer")?;
        if let Some(zero) = self.zero {
            expect(zero, Preservation::Reserved, "zero register")?;
        }
        // Some ISAs list the PC among the general registers.
        match self.get(isa.pc) {
            Some(role) if role.preservation != Preservation::Reserved => {
                Err("the program counter must be reserved".into())
            }
            _ => Ok(()),
        }
    }
}
