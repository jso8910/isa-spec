# Sources and attribution

- Jason Rosenzweig, [TAILOR](https://github.com/jso8910/isa_minimization), branch `ai-rewrite`, revision `f593f28`. All library code here was copied from it. TAILOR's own [attribution](https://github.com/jso8910/isa_minimization/blob/f593f28/docs/attribution.md) credits OpenAI Codex and Claude with parts of that branch. No root license was found there.

| Here | TAILOR source |
|---|---|
| `crates/isa-spec/src/*.rs`, except `claim.rs`, `cost.rs`, `lib.rs`, `machine.rs` and `syntax.rs` | `crates/tailor-core/src/` |
| `crates/isa-riscv/src/{definitions,core_profile}.rs` | `targets/riscv/src/` |
| `crates/isa-arm/src/{definitions,core_profile}.rs` | `targets/arm7tdmi/src/arm32/` |
| `crates/isa-arm/tests/decode.rs` | Two tests and their helpers from `targets/arm7tdmi/src/arm32/derived_effects_tests.rs` |
| `docs/evaluator.md` | `docs/evaluator.md` |

Changes from TAILOR: import paths, crate names, comments that named TAILOR files, and formatting. Tests that need TAILOR's interpreters stayed there.

- Claude wrote `claim.rs` and `docs/claims.md` for this repository. They use the translation to Z3 in `semantic_matching.rs`.
- Claude wrote `Machine` validation, decoding of stored instructions, `Runner`, big-endian memory and `crates/isa-spec/tests/machine.rs` for this repository.
- `effect_analysis.rs` follows the method of `src/program_analysis.rs` in TAILOR. The decode index in `isa_specification.rs` was written by Claude for TAILOR.
- Claude wrote `crates/isa-riscv/tests/{rv32im,machine}.rs`, the crate manifests and the README for this repository.
- Jason Rosenzweig decided that ABIs belong here, next to the ISA specifications. Claude wrote the `isa-abi` crate, both `abi.rs` definitions, `scripts/abi-fixtures.py` and `docs/abi.md`. Gemini, through the agy command-line tool, added big-endian and narrow relocations, unsigned ranges and stack return addresses, which Claude reviewed and simplified.
- Claude wrote `cost.rs`, every `costs.rs` file and `docs/costs.md`. The numbers come from these sources, and no text or code is included:
  - [Ibex](https://github.com/lowRISC/ibex), revision `35c95d7`, Apache-2.0: `doc/03_reference/pipeline_details.rst` and `rtl/ibex_decoder.sv`.
  - ARM Limited, ARM7TDMI Technical Reference Manual, ARM DDI 0210C: Table 6-23 and section 6.4.
  - [OpenRISC 1200 IP Core Specification](https://github.com/openrisc/or1200) (preliminary draft), version 0.13, revision `83ac6b4`: Table 3.2 and sections 3.2.4 and 3.3.1.
  - LLVM 23.1.7: `LanaiSchedule.td` and `LanaiInstrInfo.td`.
- Claude wrote every `syntax.rs` file, their tests, `crates/isa-testing`, `scripts/{fixtures,syntax-fixtures}.py` and `docs/syntax.md`.
- [LLVM](https://llvm.org) 23.1.7, Apache-2.0 with LLVM exceptions. `llvm-mc` generated the encodings in both `isa-riscv` test files, and with LLD the `BL` encoding in `isa-arm/tests/decode.rs`. Clang, LLD and the LLVM tools produced the data in `crates/isa-abi/tests/data`, and `llvm-mc` the data in `crates/{isa-riscv,isa-arm,isa-lanai}/tests/data`. Its output also decided details of the ARM syntax, such as signed immediates. `LanaiFrameLowering.cpp` and `LanaiDelaySlotFiller.cpp` are the source for Lanai's delay slots in `docs/evaluator.md`. No LLVM code is included.
- [RISC-V ABIs Specification](https://github.com/riscv-non-isa/riscv-elf-psabi-doc), revision `96c634b`, CC BY 4.0. Source of the ILP32 register roles, type sizes, calling convention and relocations. No specification text is included.
- Arm Limited, [Procedure Call Standard and ELF for the Arm Architecture](https://github.com/ARM-software/abi-aa) (`aapcs32`, `aaelf32`), revision `47ff1c9`, CC BY-SA 4.0 with an additional patent license. Source of the AAPCS32 register roles, type sizes, calling convention and relocations. No specification text is included.
- [RISC-V Assembly Programmer's Manual](https://github.com/riscv-non-isa/riscv-asm-manual), revision `4eca8c4`, CC BY 4.0. Source of the RV32IM aliases. No text is included.
- [RISC-V International, Unprivileged ISA, 2025-05-08](https://docs.riscv.org/reference/isa/v20250508/unpriv/colophon.html), CC BY 4.0. Reference for the RV32I, M and Zicsr encodings, effects and operand order, `fence` operands, and the signed division helpers. The Privileged Architecture manual from the same release is the reference for the machine-mode profile. No specification text or code is included.
- Advanced RISC Machines Ltd, ARM7TDMI Data Sheet, ARM DDI 0029E, August 1995, copyright 1995 ARM. Reference for the ARM encodings, effects, core profile, and the operands and restrictions in the syntax table. The manual is not included.
- ARM Limited, [ARM Architecture Reference Manual](https://documentation-service.arm.com/static/5f8dacc8f86e16515cdb865a), ARM DDI 0100I, copyright 1996-1998, 2000, 2004, 2005 ARM Limited. Reference for the [restrictions](restrictions.md#from-the-arm-architecture-reference-manual) that the data sheet does not have. No text is included.
- ARM Limited, [armasm User Guide](https://documentation-service.arm.com/static/5ea074249931941038de698a), version 5.06, ARM DUI 0473M, copyright 2010-2016 ARM. Reference for how the unified syntax (UAL) differs from the one in the data sheet. No text is included.
- Advanced RISC Machines Ltd, ARM7TDMI-S Data Sheet, ARM DDI 0084D. Reference for the PC offset and link address of `BL` in `isa-arm/tests/decode.rs`. The manual is not included.
- OpenRISC community, OpenRISC 1000 Architecture Manual, version 1.4, 20 February 2022, from [openrisc/doc](https://github.com/openrisc/doc). GPL-2.0 or later. Reference for the encodings, effects, assembly syntax and ABI in `isa-or1k`, and for the delay-slot rules in `docs/evaluator.md`. No text is included.
- Gemini, through the agy command-line tool, wrote the `isa-or1k` definitions, ABI, tests and `scripts/or1k-fixtures.py`, and the additions to `CallingConvention` that they need. Claude reviewed them against the manual, simplified them and wrote the syntax table.
- Google, [Lanai Instruction Set](http://g.co/lanai/isa), a public document that LLVM's documentation links. Reference for the encodings, effects and assembly syntax in `isa-lanai`. No text is included.
- LLVM's and Clang's Lanai targets (Apache-2.0 with LLVM exceptions, revision above) are the source of the ABI in `isa-lanai`, and of the spelling where they differ from the manual. No code is included.
- Gemini, through the agy command-line tool, wrote a first draft of `isa-lanai`. Claude corrected it against the manual, rewrote the syntax table and most of the definitions, and wrote the tests.
- [GNU binutils](https://www.gnu.org/software/binutils/) 2.45.1 and [QEMU](https://www.qemu.org) 11.2.0, GPL. They produced the data in `crates/isa-or1k/tests/data`, and QEMU also `qemu.txt` of `isa-arm` and `isa-riscv`. binutils 2.47 produced `crates/isa-arm/tests/data/registers.txt`. No code from either is included.
- Rust dependencies are listed in `Cargo.toml` and pinned in `Cargo.lock`. [Z3](https://github.com/Z3Prover/z3), MIT, is linked through the `z3` crate.
