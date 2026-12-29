//! The OpenRISC 1000 32-bit big-endian ABI.
//!
//! Source: OpenRISC 1000 Architecture Manual, version 1.4 rev 0, chapter 17
//! (Application Binary Interface).
//!
//! Notes and gaps relative to chapter 17:
//! - `e_machine` is `92` (`EM_OPENRISC`), the official ELF value used by modern
//!   toolchains; manual section 17.5.1 still lists the historical `33906`
//!   (`EM_OR32`). `e_flags` is `0` (table 17-9 lists BFD flags rather than ELF
//!   header flags).
//! - Manual table 17-4 marks `r9` (`LR`) as preserved across calls, while
//!   `l.jal`/`l.jalr` overwrite `r9` on every call; in `isa-abi`'s convention
//!   a link register is `Preservation::Caller` (matching RISC-V `ra` and Arm
//!   `lr`).
//! - Manual section 4.4 specifies that `r0` is initialized and kept zero by
//!   software convention rather than hard-wired to ignore writes, so `r0` is
//!   `Preservation::Reserved` with no entry in `Registers::constants`.
//! - Manual table 17-1 omits `long double`, `wchar_t`, and `max_align_t`;
//!   32-bit OpenRISC toolchains use 8-byte / 4-byte-aligned `long double`
//!   (same as `double`), 4-byte signed `wchar_t`, and `max_align = 4`.
//! - Relocations: section 17.5.3 defines only the six static relocations 1..=6
//!   (`R_OR32_32`, `R_OR32_16`, `R_OR32_8`, `R_OR32_CONST`, `R_OR32_CONSTH`,
//!   `R_OR32_JUMPTARG`; their numbers match modern `R_OR1K_32`, `R_OR1K_16`,
//!   `R_OR1K_8`, `R_OR1K_LO_16_IN_INSN`, `R_OR1K_HI_16_IN_INSN`,
//!   `R_OR1K_INSN_REL_26`). Relocations not numbered in the manual — rounded
//!   high-16 (`AHI16`), split store low-16 (`SLO16`), `l.adrp` page-relative
//!   (`PCREL_PG21`/`LO13`/`SLO13`), and 32-bit PC-relative data — are omitted
//!   rather than inventing numbers.

use isa_abi::{
    Abi,
    call::{CallingConvention, EvenRegister},
    data::{DataModel, Layout, VectorAlignment},
    elf::{AddendStorage, Bits, ByteOrder, Elf, Formula, Patch, Range, Relocation},
    registers::{Preservation, RegisterRole, Registers, ReturnAddress},
};

use crate::definitions::{REG_CY, REG_F, REG_FP, REG_LR, REG_OV, REG_SP, flag, gpr};

fn registers() -> Registers {
    let gprs = (0..32).map(|id: u8| {
        let aliases = match id {
            1 => vec!["sp".into()],
            2 => vec!["fp".into()],
            9 => vec!["lr".into()],
            11 => vec!["rv".into()],
            12 => vec!["rvh".into()],
            _ => vec![],
        };
        // Table 17-4: r0 (zero), r1 (SP), r10 (TLS) are reserved; r2 (FP) and
        // even registers r14..=r30 are callee-saved; r3..=r9, r11..=r13 and
        // odd registers r15..=r31 are caller-saved.
        let preservation = match id {
            0 | 1 | 10 => Preservation::Reserved,
            2 => Preservation::Callee,
            14..=30 if id.is_multiple_of(2) => Preservation::Callee,
            _ => Preservation::Caller,
        };
        RegisterRole {
            register: gpr(id),
            name: format!("r{id}"),
            aliases,
            preservation,
        }
    });
    // Status flags are undefined across calls, like caller-saved registers.
    let flags = [("f", REG_F), ("cy", REG_CY), ("ov", REG_OV)]
        .into_iter()
        .map(|(name, id)| RegisterRole {
            register: flag(id.0),
            name: format!("sr_{name}"),
            aliases: vec![],
            preservation: Preservation::Caller,
        });
    Registers {
        roles: gprs.chain(flags).collect(),
        stack_pointer: gpr(REG_SP.0),
        return_address: ReturnAddress::Register(gpr(REG_LR.0)),
        frame_pointer: gpr(REG_FP.0),
        // Section 4.4: r0 is zero by convention and is not hard-wired to ignore writes.
        constants: vec![],
    }
}

fn relocations() -> Vec<Relocation> {
    // Section 17.5.3 defines relocations 1..=6. Note that the manual table's
    // calculation column writes `A` for 1..=5 where `S + A` is intended.
    // GAP: The manual does not define numbers for split-store low-16 (SLO16),
    // rounded high-16 (AHI16), PC-relative 32-bit data, or l.adrp page
    // relocations (section 17.4 is unwritten).
    let insn = |name: &str, number, formula, range, alignment, bits| Relocation {
        name: name.into(),
        number,
        formula,
        byte_order: ByteOrder::Instruction,
        range,
        alignment,
        patches: vec![Patch::new(0, 4, bits)],
        operator: None,
    };
    vec![
        Relocation::data("R_OR32_32", 1, Formula::Absolute, 4),
        Relocation::data("R_OR32_16", 2, Formula::Absolute, 2),
        Relocation::data("R_OR32_8", 3, Formula::Absolute, 1),
        // Low 16 bits in an immediate instruction such as `l.ori`.
        insn(
            "R_OR32_CONST",
            4,
            Formula::Absolute,
            Range::Wrapping,
            1,
            vec![Bits::new(0, 0, 16)],
        )
        .operator("lo"),
        // High 16 bits in `l.movhi`; no rounding because `l.ori` zero-extends.
        insn(
            "R_OR32_CONSTH",
            5,
            Formula::Absolute,
            Range::Wrapping,
            1,
            vec![Bits::new(16, 0, 16)],
        )
        .operator("hi"),
        // Signed 26-bit word offset for `l.j`, `l.jal`, `l.bf`, `l.bnf`.
        insn(
            "R_OR32_JUMPTARG",
            6,
            Formula::PcRelative,
            Range::Signed(28),
            4,
            vec![Bits::new(2, 0, 26)],
        ),
    ]
}

pub fn abi() -> Abi {
    let word = Layout::natural(4);
    // Table 17-1: 8-byte scalar types are 4-byte aligned on 32-bit OpenRISC.
    let double = Layout { size: 8, align: 4 };
    Abi {
        name: "or1k".into(),
        registers: registers(),
        data: DataModel {
            char_signed: true,
            short: Layout::natural(2),
            int: word,
            long: word,
            long_long: double,
            pointer: word,
            float: word,
            double,
            long_double: double,
            wchar: word,
            wchar_signed: true,
            max_align: 4,
            // Table 17-2 aligns vectors of 8 bytes to 8. That is only possible
            // with an extension that needs more alignment of the stack.
            vectors: VectorAlignment::Element,
        },
        // Section 17.2.1 & 17.2.2: stack pointer and frames are word aligned.
        stack_alignment: 4,
        call: CallingConvention {
            arguments: (3..=8).map(gpr).collect(),
            results: vec![gpr(11), gpr(12)],
            // Section 17.2.3: 64-bit arguments are not even-register aligned.
            even_register: EvenRegister::Never,
            by_reference_above: Some(8),
            // Section 17.2.3: structures and unions are always passed by pointer.
            aggregates_by_reference: true,
            spilled_aggregates_by_reference: false,
            // Section 17.2.3: arguments are never split across registers and stack.
            split_arguments: false,
            // Section 17.2.3: variadic arguments are always passed on the stack.
            variadic_on_stack: true,
            max_stack_argument_alignment: 4,
            // Section 17.2.4 & 17.2.5: scalars up to 64 bits return in r11:r12;
            // structures and unions return via hidden pointer in r3.
            max_direct_scalar: 8,
            max_direct_aggregate: 0,
            // Section 17.2.5.
            returns_result_address: true,
            // Section 17.2.1 & 17.2.2: 128 bytes below SP reserved for leaf functions.
            red_zone: 128,
        },
        elf: Elf {
            machine: 92,
            flags: 0,
            addends: AddendStorage::Record,
            relocations: relocations(),
        },
    }
}
