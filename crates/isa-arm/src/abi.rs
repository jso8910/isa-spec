//! The Arm base procedure call standard (AAPCS32) for ARM state.
//!
//! Source: Arm `aapcs32.rst` and `aaelf32.rst`. R9 is the callee-saved
//! variable register v6, as on bare-metal targets. ARMv4T has no MOVW or
//! MOVT, so an address comes from a data word (`R_ARM_ABS32`). Thumb
//! interworking is not described.
use isa_abi::{
    Abi,
    call::{CallingConvention, EvenRegister},
    data::{DataModel, Layout, VectorAlignment},
    elf::{AddendStorage, Bits, ByteOrder, Elf, Formula, Patch, Range, Relocation},
    registers::{Preservation, RegisterRole, Registers, ReturnAddress},
};

use crate::definitions::{REG_C, REG_LR, REG_N, REG_V, REG_Z, flag, gpr};

fn registers() -> Registers {
    let core = (0..16).map(|id: u8| {
        let number = format!("r{id}");
        // The special registers print by name. Others print by number.
        let (name, aliases) = match id {
            0..=3 => (number, vec![format!("a{}", id + 1)]),
            4..=8 => (number, vec![format!("v{}", id - 3)]),
            9 => (number, vec!["v6".into(), "sb".into()]),
            10 => (number, vec!["v7".into(), "sl".into()]),
            11 => (number, vec!["v8".into(), "fp".into()]),
            12 => (number, vec!["ip".into()]),
            13 => ("sp".into(), vec![number]),
            14 => ("lr".into(), vec![number]),
            _ => ("pc".into(), vec![number]),
        };
        RegisterRole {
            register: gpr(id),
            name,
            aliases,
            preservation: match id {
                4..=11 => Preservation::Callee,
                13 | 15 => Preservation::Reserved,
                _ => Preservation::Caller,
            },
        }
    });
    // The flags are undefined on entry and return, like a caller-saved value.
    let flags = [("n", REG_N), ("z", REG_Z), ("c", REG_C), ("v", REG_V)]
        .into_iter()
        .map(|(name, id)| RegisterRole {
            register: flag(id.0),
            name: format!("cpsr_{name}"),
            aliases: vec![],
            preservation: Preservation::Caller,
        });
    Registers {
        roles: core.chain(flags).collect(),
        stack_pointer: gpr(13),
        return_address: ReturnAddress::Register(gpr(REG_LR.0)),
        frame_pointer: gpr(11),
        constants: vec![],
    }
}

fn relocations() -> Vec<Relocation> {
    // A signed word offset. The addend includes the PC's 8-byte lead.
    let branch = |name: &str, number| Relocation {
        name: format!("R_ARM_{name}"),
        number,
        formula: Formula::PcRelative,
        byte_order: ByteOrder::Instruction,
        range: Range::Signed(26),
        alignment: 4,
        patches: vec![Patch::new(0, 4, vec![Bits::new(2, 0, 24)])],
        operator: None,
    };
    vec![
        Relocation::data("R_ARM_ABS32", 2, Formula::Absolute, 4),
        Relocation::data("R_ARM_REL32", 3, Formula::PcRelative, 4),
        // Unconditional BL.
        branch("CALL", 28),
        // B, and conditional BL.
        branch("JUMP24", 29),
    ]
}

pub fn aapcs32() -> Abi {
    let word = Layout::natural(4);
    let double = Layout::natural(8);
    let arguments: Vec<_> = (0..4).map(gpr).collect();
    Abi {
        name: "aapcs32".into(),
        registers: registers(),
        data: DataModel {
            char_signed: false,
            short: Layout::natural(2),
            int: word,
            long: word,
            long_long: double,
            pointer: word,
            float: word,
            double,
            long_double: double,
            wchar: word,
            wchar_signed: false,
            max_align: 8,
            // The document says 8 for vectors of 8 and 16 bytes, and nothing about
            // others. There this follows GCC and Clang.
            vectors: VectorAlignment::Size { limit: 8 },
        },
        stack_alignment: 8,
        call: CallingConvention {
            results: arguments[..2].to_vec(),
            arguments,
            even_register: EvenRegister::Always,
            by_reference_above: None,
            aggregates_by_reference: false,
            spilled_aggregates_by_reference: false,
            split_arguments: true,
            variadic_on_stack: false,
            max_stack_argument_alignment: 8,
            max_direct_scalar: 8,
            max_direct_aggregate: 4,
            returns_result_address: false,
            red_zone: 0,
        },
        elf: Elf {
            machine: 40,
            // EABI version 5.
            flags: 0x0500_0000,
            addends: AddendStorage::InPlace,
            relocations: relocations(),
        },
    }
}
