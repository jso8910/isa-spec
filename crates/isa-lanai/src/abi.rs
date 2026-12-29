//! The Lanai 32-bit big-endian ABI.
//!
//! Source: LLVM's Lanai backend (`LanaiRegisterInfo.{td,cpp}`,
//! `LanaiCallingConv.td`, `LanaiFrameLowering.{h,cpp}`, `LanaiISelLowering.cpp`,
//! `LanaiAsmPrinter.cpp`, `LanaiAsmBackend.cpp`, `LanaiELFObjectWriter.cpp`,
//! `LanaiMCAsmInfo.cpp`, `ELFRelocs/Lanai.def`) and Clang's Lanai target files
//! (`Targets/Lanai.{h,cpp}`, `CodeGen/Targets/Lanai.cpp`).
//!
//! # Return address
//!
//! The caller computes it (`add %pc, 16, %rca`), pushes it with
//! `st %rca, [--%sp]` and branches, so it is at `0[%sp]` on entry. The return
//! `ld -4[%fp], %pc` is followed by `add %fp, 0, %sp`, which pops it.
//!
//! # Differences from Clang
//!
//! Code from Clang's Lanai target cannot be linked with code that follows this
//! ABI if a call between them needs one of these:
//!
//! - The address for a returned structure. Clang passes it on the stack before
//!   the other arguments. Here it is the first argument, so in `%r6`.
//! - Variadic functions. Clang passes even their named arguments on the stack.
//!   Here only the variadic ones go there, and structures among them always as
//!   a pointer. In Clang that depends on the arguments before them.
//! - Arguments narrower than a word. Clang's callers do not extend those in
//!   registers, but its callees do. Here the caller extends them.

use isa_abi::{
    Abi,
    call::{CallingConvention, EvenRegister},
    data::{DataModel, Layout, VectorAlignment},
    elf::{AddendStorage, Bits, ByteOrder, Elf, Formula, Patch, Range, Relocation},
    registers::{Preservation, RegisterRole, Registers, ReturnAddress},
};

use crate::definitions::{REG_C, REG_FP, REG_N, REG_SP, REG_V, REG_Z, flag, gpr};

fn registers() -> Registers {
    // `LanaiRegisterInfo.td` and, for `rca`, `rr1` and `rr2`, Clang's
    // `GCCRegAliases`. The reserved registers are those of
    // `LanaiRegisterInfo::getReservedRegs`. `LanaiCallingConv.td` lists no
    // callee-saved register, but every function restores `fp`.
    let gprs = (0..32).map(|id: u8| {
        let numbered = format!("r{id}");
        let role = match id {
            2 => Some("pc"),
            4 => Some("sp"),
            5 => Some("fp"),
            8 => Some("rv"),
            10 => Some("rr1"),
            11 => Some("rr2"),
            15 => Some("rca"),
            _ => None,
        };
        let (name, aliases) = match role {
            Some(name) => (name.into(), vec![numbered]),
            None => (numbered, vec![]),
        };
        let preservation = match id {
            0 | 1 | 2 | 4 | 10 | 11 | 15 => Preservation::Reserved,
            5 => Preservation::Callee,
            _ => Preservation::Caller,
        };
        RegisterRole {
            register: gpr(id),
            name,
            aliases,
            preservation,
        }
    });
    let flags = [("z", REG_Z), ("n", REG_N), ("v", REG_V), ("c", REG_C)]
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
        return_address: ReturnAddress::Stack { offset: 0 },
        frame_pointer: gpr(REG_FP.0),
        constants: vec![(gpr(0), 0), (gpr(1), u32::MAX)],
    }
}

fn relocations() -> Vec<Relocation> {
    // From `ELFRelocs/Lanai.def`, `LanaiAsmBackend.cpp`, `LanaiInstrFormats.td`,
    // and `LanaiMCAsmInfo.cpp`. `LanaiAsmBackend.cpp` documents the actual
    // split bitmasks `0x7cffff` (R_LANAI_21) and `0x7cfffc` (R_LANAI_21_F)
    // matching `InstSLI`/`InstSLS`, and bits 24:2 for `R_LANAI_25` (`InstBR`,
    // preserving the condition invert bit in bit 0).
    let insn = |name: &str, number, range, alignment, bits| Relocation {
        name: name.into(),
        number,
        formula: Formula::Absolute,
        byte_order: ByteOrder::Instruction,
        range,
        alignment,
        patches: vec![Patch::new(0, 4, bits)],
        operator: None,
    };
    vec![
        // 21-bit symbol relocation for `SLI` and `SLS` (bits 22:18 and 15:0).
        insn(
            "R_LANAI_21",
            1,
            Range::Unsigned(21),
            1,
            vec![Bits::new(0, 0, 16), Bits::new(16, 18, 5)],
        ),
        // 21-bit word-aligned symbol relocation (bits 22:18 and 15:2).
        insn(
            "R_LANAI_21_F",
            2,
            Range::Unsigned(21),
            4,
            vec![Bits::new(2, 2, 14), Bits::new(16, 18, 5)],
        ),
        // 25-bit absolute branch target in `BR` (bits 24:2; bits 1:0 are 0 and I).
        insn(
            "R_LANAI_25",
            3,
            Range::Unsigned(25),
            4,
            vec![Bits::new(2, 2, 23)],
        ),
        Relocation::data("R_LANAI_32", 4, Formula::Absolute, 4),
        // Upper 16 bits in `ADD_RI_HI` / `MOVHI`; paired with `or` (`lo`), so no rounding.
        insn(
            "R_LANAI_HI16",
            5,
            Range::Wrapping,
            1,
            vec![Bits::new(16, 0, 16)],
        )
        .operator("hi"),
        // Lower 16 bits in `OR_RI_LO` / `ADD_RI_LO`.
        insn(
            "R_LANAI_LO16",
            6,
            Range::Wrapping,
            1,
            vec![Bits::new(0, 0, 16)],
        )
        .operator("lo"),
    ]
}

pub fn abi() -> Abi {
    let word = Layout::natural(4);
    let double = Layout::natural(8);
    Abi {
        name: "lanai".into(),
        registers: registers(),
        // From Clang's `LanaiTargetInfo` (default 32-bit `TargetInfo` values)
        // and LLVM's `E-m:e-p:32:32-i64:64-a:0:32-n32-S64` data layout.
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
            max_align: 8,
            // No document is known. Clang uses the size, which can be more than
            // the stack has.
            vectors: VectorAlignment::Element,
        },
        // `LanaiFrameLowering.h`: `StackAlignment = Align(8)`.
        stack_alignment: 8,
        call: CallingConvention {
            // `LanaiCallingConv.td`: R6, R7, R18, R19 for arguments; RV (r8), R9 for results.
            arguments: vec![gpr(6), gpr(7), gpr(18), gpr(19)],
            results: vec![gpr(8), gpr(9)],
            even_register: EvenRegister::Never,
            by_reference_above: None,
            aggregates_by_reference: false,
            // Clang `LanaiABIInfo::classifyArgumentType`: an aggregate that
            // fits in the remaining registers is passed directly in them;
            // otherwise remaining registers are exhausted and it passes byval
            // (by pointer on the stack in `LanaiISelLowering::LowerCCCCallTo`).
            spilled_aggregates_by_reference: true,
            // Clang `LanaiABIInfo::shouldUseInReg`: multi-word scalars do not
            // split across registers and the stack.
            split_arguments: false,
            // `LanaiCallingConv.td` & `CC_Lanai32_VarArg`: variadic args go on stack.
            variadic_on_stack: true,
            // `CCAssignToStack<4, 4>`.
            max_stack_argument_alignment: 4,
            // `RetCC_Lanai32` returns scalars up to 64 bits in `%rv:%r9`;
            // aggregates return via hidden `sret` pointer, copied to `%rv`.
            max_direct_scalar: 8,
            max_direct_aggregate: 0,
            returns_result_address: true,
            red_zone: 0,
        },
        elf: Elf {
            // `ELF::EM_LANAI = 244`, `SHT_RELA` (`HasRelocationAddend_ = true`).
            machine: 244,
            flags: 0,
            addends: AddendStorage::Record,
            relocations: relocations(),
        },
    }
}
