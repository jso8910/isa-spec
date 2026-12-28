# isa-spec

Executable instruction-set specifications in Rust. One description of each instruction drives decoding, concrete evaluation, register and memory access analysis, and Z3 equivalence checks.

| Crate | Contents |
|---|---|
| `isa-spec` | Bit patterns, encodings, instruction effects, evaluator, access analysis and Z3 checker. Independent of any ISA. |
| `isa-riscv` | RV32IM, plus core-defined CSRs, traps and MRET |
| `isa-arm` | ARM7TDMI ARM state, plus core-defined modes, SWI and undefined traps |

## Use

Pin an exact commit in `Cargo.toml`. Cargo finds each crate inside the repository.

```toml
[dependencies]
isa-spec = { git = "https://github.com/OWNER/isa-spec", rev = "COMMIT" }
isa-riscv = { git = "https://github.com/OWNER/isa-spec", rev = "COMMIT" }
```

To try local edits, add this to the consumer's workspace `Cargo.toml` and remove it before committing.

```toml
[patch."https://github.com/OWNER/isa-spec"]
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

- The evaluator agrees with Z3 on every expression operator, at several widths.
- LLVM's encodings of 46 of the 47 instructions in the default RV32IM specification decode to the right instruction. Their results match an oracle written from the manual, on edge and random operands. FENCE.TSO is not covered.
- The ARM decode index agrees with a linear scan, and every form is reached.

## Limits

- The specifications are tested, not proved. They have not been compared instruction by instruction with the official Sail models.
- ARM results and the RISC-V machine-mode profile are compared with interpreters only in TAILOR, not here.
- The Z3 checker compares decoded instruction sequences. It does not prove a rule for every register and immediate.
- RISC-V alignment rules are not modelled. See `isa-riscv/src/definitions.rs` for the full conventions.

See [the evaluator](docs/evaluator.md) and [attribution](docs/attribution.md). No license has been chosen yet.
