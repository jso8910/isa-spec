//! The ILP32 ABI: RV32 with integer registers only.
//!
//! Source: RISC-V psABI, `riscv-cc.adoc` and `riscv-elf.adoc`. Relocations
//! for linker relaxation, position-independent code and thread-local storage
//! are left out.
use isa_abi::{
    Abi,
    call::{CallingConvention, EvenRegister},
    data::{DataModel, Layout, VectorAlignment},
    elf::{AddendStorage, Bits, ByteOrder, Elf, Formula, Patch, Range, Relocation},
    registers::{Preservation, RegisterRole, Registers, ReturnAddress},
};

use crate::definitions::{REG_SP, gpr};

const ABI_NAMES: [&str; 32] = [
    "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
    "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
    "t5", "t6",
];

fn registers() -> Registers {
    let roles = (0..32).map(|id: u8| {
        let mut aliases = vec![format!("x{id}")];
        if id == 8 {
            aliases.push("fp".into());
        }
        RegisterRole {
            register: gpr(id),
            name: ABI_NAMES[usize::from(id)].into(),
            aliases,
            preservation: match id {
                0 | 2..=4 => Preservation::Reserved,
                8 | 9 | 18..=27 => Preservation::Callee,
                _ => Preservation::Caller,
            },
        }
    });
    Registers {
        roles: roles.collect(),
        stack_pointer: gpr(REG_SP.0),
        return_address: ReturnAddress::Register(gpr(1)),
        frame_pointer: gpr(8),
        constants: vec![(gpr(0), 0)],
    }
}

// Immediate fields of the instruction formats, as (value bit, field bit, width).
fn u_type(offset: u32) -> Patch {
    Patch {
        rounding: 0x800,
        ..Patch::new(offset, 4, vec![Bits::new(12, 12, 20)])
    }
}

fn i_type(offset: u32) -> Patch {
    Patch::new(offset, 4, vec![Bits::new(0, 20, 12)])
}

fn at_place(bits: Vec<Bits>) -> Patch {
    Patch::new(0, 4, bits)
}

fn s_type() -> Patch {
    at_place(vec![Bits::new(0, 7, 5), Bits::new(5, 25, 7)])
}

fn relocations() -> Vec<Relocation> {
    use Formula::{Absolute, PcRelative, SameAsHighPart};
    let b_type = at_place(vec![
        Bits::new(1, 8, 4),
        Bits::new(5, 25, 6),
        Bits::new(11, 7, 1),
        Bits::new(12, 31, 1),
    ]);
    let j_type = at_place(vec![
        Bits::new(1, 21, 10),
        Bits::new(11, 20, 1),
        Bits::new(12, 12, 8),
        Bits::new(20, 31, 1),
    ]);
    let relocation = |name: &str, number, formula, range, patches| Relocation {
        name: format!("R_RISCV_{name}"),
        number,
        formula,
        byte_order: ByteOrder::Instruction,
        range,
        // Only jumps and branches have a limited range, in steps of 2 bytes.
        alignment: if matches!(range, Range::Signed(_)) {
            2
        } else {
            1
        },
        patches,
        operator: None,
    };
    vec![
        Relocation::data("R_RISCV_32", 1, Absolute, 4),
        relocation("BRANCH", 16, PcRelative, Range::Signed(13), vec![b_type]),
        relocation("JAL", 17, PcRelative, Range::Signed(21), vec![j_type]),
        // AUIPC then JALR.
        relocation(
            "CALL_PLT",
            19,
            PcRelative,
            Range::Wrapping,
            vec![u_type(0), i_type(4)],
        ),
        relocation(
            "PCREL_HI20",
            23,
            PcRelative,
            Range::Wrapping,
            vec![u_type(0)],
        )
        .operator("%pcrel_hi"),
        relocation(
            "PCREL_LO12_I",
            24,
            SameAsHighPart,
            Range::Wrapping,
            vec![i_type(0)],
        )
        .operator("%pcrel_lo"),
        relocation(
            "PCREL_LO12_S",
            25,
            SameAsHighPart,
            Range::Wrapping,
            vec![s_type()],
        )
        .operator("%pcrel_lo"),
        relocation("HI20", 26, Absolute, Range::Wrapping, vec![u_type(0)]).operator("%hi"),
        relocation("LO12_I", 27, Absolute, Range::Wrapping, vec![i_type(0)]).operator("%lo"),
        relocation("LO12_S", 28, Absolute, Range::Wrapping, vec![s_type()]).operator("%lo"),
    ]
}

pub fn ilp32() -> Abi {
    let word = Layout::natural(4);
    let double = Layout::natural(8);
    let arguments: Vec<_> = (10..18).map(gpr).collect();
    Abi {
        name: "ilp32".into(),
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
            long_double: Layout::natural(16),
            wchar: word,
            wchar_signed: true,
            max_align: 16,
            // Clang does not follow the document here, and uses the size.
            vectors: VectorAlignment::Element,
        },
        stack_alignment: 16,
        call: CallingConvention {
            results: arguments[..2].to_vec(),
            arguments,
            even_register: EvenRegister::VariadicOnly,
            by_reference_above: Some(8),
            aggregates_by_reference: false,
            spilled_aggregates_by_reference: false,
            split_arguments: true,
            variadic_on_stack: false,
            max_stack_argument_alignment: 16,
            max_direct_scalar: 8,
            max_direct_aggregate: 8,
            returns_result_address: false,
            red_zone: 0,
        },
        elf: Elf {
            machine: 243,
            flags: 0,
            addends: AddendStorage::Record,
            relocations: relocations(),
        },
    }
}
