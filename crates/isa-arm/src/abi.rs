//! The Arm base procedure call standard (AAPCS32) for ARM state.
//!
//! Source: Arm `aapcs32.rst` and `aaelf32.rst`. R9 is the callee-saved
//! variable register v6, as on bare-metal targets. ARMv4T has no MOVW or
//! MOVT, so an address comes from a data word (`R_ARM_ABS32`). Thumb
//! interworking is not described.
use isa_abi::{
    Abi,
    call::{CallingConvention, EvenRegister},
    data::{DataModel, Layout},
    elf::{AddendStorage, Bits, Elf, Formula, Patch, Relocation},
    registers::{Preservation, RegisterRole, Registers},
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
        return_address: gpr(REG_LR.0),
        frame_pointer: gpr(11),
        zero: None,
    }
}

fn relocations() -> Vec<Relocation> {
    let relocation = |name: &str, number, formula, bits| Relocation {
        name: format!("R_ARM_{name}"),
        number,
        formula,
        signed_bits: None,
        alignment: 1,
        patches: vec![Patch {
            offset: 0,
            rounding: 0,
            bits: vec![bits],
        }],
    };
    let word = Bits::new(0, 0, 32);
    // A signed word offset. The addend includes the PC's 8-byte lead.
    let branch = |name, number| Relocation {
        signed_bits: Some(26),
        alignment: 4,
        ..relocation(name, number, Formula::PcRelative, Bits::new(2, 0, 24))
    };
    vec![
        relocation("ABS32", 2, Formula::Absolute, word),
        relocation("REL32", 3, Formula::PcRelative, word),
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
        },
        stack_alignment: 8,
        call: CallingConvention {
            results: arguments[..2].to_vec(),
            arguments,
            even_register: EvenRegister::Always,
            by_reference_above: None,
            max_stack_argument_alignment: 8,
            max_direct_scalar: 8,
            max_direct_aggregate: 4,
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
