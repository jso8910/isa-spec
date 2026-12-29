# Costs of instructions

A cost is the number of clock cycles by which an instruction makes a program
longer on one processor, if memory answers without waiting. It says nothing about
correctness, and running a program here is no measurement of real hardware.

The numbers belong to a processor, not to an ISA. So each ISA crate has them in a
file of its own, `src/costs.rs`, with the source of each number, and no definition
of an instruction mentions them.

| ISA | Processor |
|---|---|
| RV32IM | Ibex |
| ARM | ARM7TDMI |
| OpenRISC | OR1200 with rotations turned on, which is not its default |
| Lanai | LLVM's model of Lanai, because no manual gives timings |

`Machine::costs` is a list of tables, and the first one counts. Without a table,
every instruction costs 1.

## A table

```rust
CostTable::new("My processor")
    .row(["add", "sub"], 1)
    .row(["add/shifted"], 2)
    .row(["branch"], Cost::from(3).without_effect(1))
    .row(["mul"], Cost::from(1).varying(factor_bytes, cycles(2)))
```

- A row names instructions, and all their forms get its cost. A row for
  `INSTRUCTION/FORM` counts before that of its instruction.
- The number may be an expression that uses fields of the instruction, such as the
  number of registers in a list. All expressions have `CYCLES_WIDTH` bits.
- `without_effect` is the whole cost if the instruction writes nothing, such as for
  a branch that is not taken or a false condition.
- `varying` adds cycles that depend on values in registers. Its second part is the
  typical number, for a comparison that does not know them.

`Machine::validate` refuses a table that leaves out a form, names one that does not
exist, or has two rows for the same name. It also refuses expressions of another
width, and those that use a field that the form does not have, a register that does
not exist, registers outside of `varying`, or memory, and a `without_effect` for an
instruction that always has an effect.

## Reading it

- `Step::cycles` and `WriteSet::cycles` are the exact cost with the real operands
  and the real condition.
- `PreparedInstruction::expected_cycles` is for comparing two ways to calculate
  something. It gets the registers whose values are known. If a value matters and
  is not known, the typical number counts. The condition is never known, so the
  higher cost counts.

ARM's typical numbers for its six multiplications are not measured yet. They stand
for a factor of 16 bits.

## Tests

- `crates/isa-*/tests/costs.rs` read the tables a second time, by the names of the
  assembly forms, and compare random words of every form. They also run small
  programs whose cycles are counted by hand.
- ARM's multiplications are run with factors at every limit, with and without a
  sign.
- `crates/isa-spec/tests/machine.rs` has the default and the tables that must be
  refused.
