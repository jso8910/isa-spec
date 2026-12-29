# isa-spec

Executable instruction-set specifications in Rust. One description of each instruction drives decoding, concrete evaluation, register and memory access analysis, and Z3 equivalence checks.

| Crate | Contents |
|---|---|
| `isa-spec` | Bit patterns, encodings, assembly syntax, instruction effects, evaluator, access analysis, and two uses of Z3: comparing instruction sequences, and [asking whether an expression is always true](docs/claims.md). Independent of any ISA. |
| `isa-abi` | Application binary interfaces: register roles, C type sizes, argument passing and ELF relocations. Independent of any ISA. |
| `isa-riscv` | RV32IM and its assembly syntax, plus core-defined CSRs, traps and MRET. The ILP32 ABI. |
| `isa-arm` | ARM7TDMI ARM state and its assembly syntax, plus core-defined modes, SWI and undefined traps. The AAPCS32 base ABI. |
| `isa-or1k` | OpenRISC 1000's 32-bit integer instructions (ORBIS32) and their assembly syntax. Big-endian, with a delay slot. Its ABI. |
| `isa-lanai` | Google's Lanai and its assembly syntax. Big-endian, with condition codes and one or two delay slots. An ABI close to Clang's. |
| `isa-testing` | Checks of assembly syntax, of [costs](docs/costs.md), and of instructions against QEMU, that the tests of several ISAs share. |

## Use

Pin an exact commit in `Cargo.toml`. Cargo finds each crate inside the repository.

```toml
[dependencies]
isa-spec = { git = "https://github.com/jso8910/isa-spec", rev = "COMMIT" }
isa-riscv = { git = "https://github.com/jso8910/isa-spec", rev = "COMMIT" }
```

To try local edits, add this to the consumer's workspace `Cargo.toml` and remove it before committing.

```toml
[patch."https://github.com/jso8910/isa-spec"]
isa-spec = { path = "../isa-spec/crates/isa-spec" }
isa-riscv = { path = "../isa-spec/crates/isa-riscv" }
```

## Build and test

You need Rust 1.95 and Z3 with its development files.

```sh
cargo fmt --check
cargo test
```

## What is checked

- The evaluator agrees with Z3 on every expression operator, at several widths, and on memory in both byte orders.
- The answers to [claims about expressions](docs/claims.md#tests) agree with trying every state, and the evaluator replays every counterexample.
- All three ISAs pass `Machine::validate`, so no two encodings overlap. On toy ISAs, the overlap check agrees with an exhaustive search.
- LLVM's encodings of all 47 instructions in the default RV32IM specification decode to the right instruction. Their results match an oracle written from the manual, on edge and random operands.
- Every RV32IM instruction and 889 of the 915 ARM forms, with all jumps, do the same as in QEMU 11.2, for up to 200 random states of each form. At least 53 of them have an effect, for example because the condition is true. `fence` and `fence.tso` have none. QEMU's user mode refuses [the other 26](docs/evaluator.md#arm-forms-that-copy-the-spsr), which return from exceptions. See [comparison with QEMU](docs/evaluator.md#comparison-with-qemu).
- The machine-mode profile gets the same treatment: the six Zicsr instructions on every default CSR, ECALL, EBREAK, MRET and the illegal-instruction trap, from random states.
- The ILP32 and AAPCS32 definitions agree with Clang and LLD 23.1.7. See [the ABI guide](docs/abi.md).
- The RV32IM and ARM assembly syntax agree with `llvm-mc` 23.1.7 on encodings and text. See [the syntax guide](docs/syntax.md).
- OpenRISC's encodings and syntax agree with GNU binutils 2.45.1, for random operands of every instruction. Results, flags, memory and delay slots agree with QEMU 11.2 on 1,387 cases, except for two flags where QEMU contradicts the manual (below).
- Lanai's encodings and syntax agree with `llvm-mc` 23.1.7 on random operands of every form, and argument passing and type layouts with Clang. Its effects agree with a second reading of the manual, written separately in the tests, on random instructions and states.
- The ARM decode index agrees with a linear scan, and every form is reached.

## Limits

- The specifications are tested, not proved. They have not been compared instruction by instruction with the official Sail models.
- QEMU has no ARM7TDMI. ARM is compared with its SA-1110, and BX with its newest ARM processor. For 100 forms that copy the SPSR to the CPSR, only the address where they land is compared.
- Custom CSRs are covered only by configuration tests here. Memory access faults, interrupts and lower privilege modes are not in the RISC-V specification.
- Mixed instruction sizes and second delay slots are tested on toy ISAs only.
- OpenRISC: QEMU sets the overflow flag of `l.sub` and the carry flag of `l.mulu` against the manual, so those two flags are checked by arithmetic instead. The result of dividing by zero is undefined in the manual, and QEMU crashes on `i32::MIN / -1`. Both are [marked](docs/evaluator.md#undefined-cases), and `definitions.rs` says what is assumed. `unsupported_by_spec()` lists the instructions left out, and `l.adrp` has no assembly syntax.
- The OpenRISC ABI has no independent check, because no compiler for it was available here. Its relocations are the six that the manual numbers.
- Lanai's effects have no comparison with an independent program yet, so both readings of its manual could share a mistake. Its relocations are not compared with a linker, because LLD does not support it. Its ABI differs from Clang's in three ways, which `isa-lanai/src/abi.rs` lists. LLVM prints `or %r9, %rca, %pc` as `bt %r9 add %rca`, although it is not an addition.
- The ARM effects describe aligned loads and stores only, so `isa_arm::machine()` requires them. The core rotates misaligned words instead.
- `Z3EquivalenceManager` compares decoded instruction sequences. It does not prove a rule for every register and immediate, and does not know [undefined cases](docs/evaluator.md#undefined-cases). [Claims](docs/claims.md) can be about unknown ones, but the caller has to turn instructions into expressions.
- The RISC-V effects have no alignment rule. `isa_riscv::machine()` requires aligned loads and stores, because the manual leaves misaligned ones to the environment. See `isa-riscv/src/definitions.rs` for the full conventions.

See [the evaluator](docs/evaluator.md), [the costs of instructions](docs/costs.md), [the ABI guide](docs/abi.md), [the syntax guide](docs/syntax.md), [the restrictions on operands](docs/restrictions.md) and [attribution](docs/attribution.md).
