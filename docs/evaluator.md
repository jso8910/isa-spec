# Concrete evaluation of instruction semantics

`isa_spec::evaluator` runs the effects in an `ISA` on concrete values. Use it
as an oracle for a native interpreter or a new ISA definition. It walks
expression trees, so it does not replace the native interpreters.

```rust
use isa_spec::evaluator::{PcConvention, PreparedInstruction};

let decoded = isa.decode(&bits).expect("legal encoding");
let instruction = PreparedInstruction::new(&decoded, &isa)?; // once per encoding
let target = PcConvention::RV32.step(&instruction, &mut state)?; // many times
```

A `Machine` adds what the effects do not say: byte orders, instruction
alignment, the PC read offset, delay slots and data alignment. `Runner` runs a
program that is stored in the state's memory.

```rust
let mut runner = isa_spec::evaluator::Runner::new(&machine)?; // validates it
while state.registers[&pc].value != exit {
    let step = runner.step(&mut state)?;
}
```

## API

| Item | Purpose |
|---|---|
| `PreparedInstruction::new` | Substitute fields and derived values, fold constants, check widths and register names |
| `PreparedInstruction::writes`, `writes_into` | Compute a `WriteSet` from the pre-state without changing it. `writes_into` reuses buffers. |
| `WriteSet::{registers, memory, pc, commit}` | Inspect the simultaneous writes or apply them |
| `WriteSet::undefined`, `Step::undefined`, `PcConvention::undefined` | Why the manual does not define the instruction in this state, if so |
| `PreparedInstruction::execute` | Compute and commit. Return the value written to the PC, if any. |
| `PreparedInstruction::for_machine` | `new` with the byte order, alignment rule, delay slots and [costs](costs.md) of a `Machine` |
| `WriteSet::cycles`, `Step::cycles`, `PreparedInstruction::expected_cycles` | [What an instruction costs](costs.md) |
| `PreparedInstruction::delay_slots` | Delay slots of a decoded instruction |
| `PreparedInstruction::{effects, undefined_cases, cost}` | The prepared expressions, for another evaluator |
| `PreparedInstruction::with_data_endianness` | Choose the byte order alone |
| `PcConvention::step` | `execute` with a PC read offset and a fallthrough rule, for one decoded instruction |
| `Runner::{new, step, in_delay_slot}` | Fetch, decode and run a `Machine`'s program, with delay slots |
| `Runner::{transfer, set_transfer}` | The jump that waits for its delay slots, to go on with another runner or evaluator |
| `evaluate`, `evaluate_with_endianness` | Evaluate one expression that has no fields or derived values |
| `ReadState`, `State` | Adapter traits for a target's registers and bytes, and for [unknown values](#unknown-values) |

`MachineState` implements `State` as a sparse map. It is the type of a Z3
counterexample. An absent register or byte is an error on reads and writes, so
insert a placeholder for each location a program may define. A dense adapter
can report `Unmapped`, `Uninitialized`, `ReadOnly` and `Misaligned` separately.
`register_width` describes a register that exists even if it has no value yet.

## Semantics

1. All guards, destinations and values read the pre-state. Writes commit
   together after every check passes, so an error leaves the state unchanged.
2. Two enabled writes to one register or byte are an error, even with equal
   values. The Z3 model instead keeps the last effect. Definitions should
   exclude such encodings with a form predicate, such as `fields_differ` for an
   instruction with two results.
3. A disabled effect and the untaken arm of a `Select` do not read state. A
   predicated load therefore cannot fault. Their widths are still checked.
4. Conditions fixed by the encoding are decided in `new`. What they rule out
   is not part of the decoded instruction and is not checked. The ARM store
   definition relies on this to cover byte and word transfers.
5. A register named by the encoding must be in `ISA::registers`, or be the SP
   or PC, with the same identifier width and value width.
6. Memory is little-endian unless the caller or the `Machine` chooses
   big-endian. Byte addresses wrap at the address width.

### Undefined cases

A manual can leave the result undefined for some values, for example a division
by zero. An encoding cannot exclude them, so the form says so with
`undefined_if(condition, reason)`. A form can have several.

- The effects still give some value, and the evaluator calculates it. **This is an
  assumption about the hardware. Nothing about the instruction may be relied on
  then, also not its flags.** `WriteSet::undefined` gives the reason.
- A proof about the instruction must therefore show that every condition is
  false. `effect_analysis` counts what they read. `Z3EquivalenceManager` does not
  look at them.
- A condition reads the state before the instruction, and the PC like an effect.
- It counts even if the instruction's own condition is false, because the manuals
  do not say that it does not.

### Unknown values

A source can leave open what a register holds after an instruction that is otherwise
defined. `Effect::write_register_known_if(guard, known, register, value)` says so: if
`known` is false, the register gets a value that nobody knows, and not its old one. The
value of a register write is therefore a `RegisterValue`, which is `Known(value)` or
`KnownIf { condition, value }`. It is a type of its own, so that code which does not handle
the second case does not compile.

- Each execution gives a new unknown value. Everything that reads the register before the
  next write gets the same one.
- The evaluator asks the state for it, with `ReadState::unknown_value`. **A state that does
  not answer gets the error `Fault::Unknown`.** So nobody gets some value without asking
  for it.
- `value` is not evaluated if it does not count.
- An instruction must not leave the PC unknown. Preparing or running one is an error.
- For `effect_analysis`, the register is definitely written, because the old value is gone.
- `Z3EquivalenceManager` takes a new unknown for each instruction of each side.
- The rest of the instruction can be relied on, unlike in an undefined case.

Only Lanai uses this, for [some flags](restrictions.md#lanai).

Registers that a manual forbids are no instructions instead. See
[the restrictions](restrictions.md).

Every error is an `EvalError`: an unresolved or recursive name, a width
mismatch, an unknown register, a refused access or a conflicting write.

With `Machine::strict_alignment`, a load or store whose address is not a
multiple of its size is a `Misaligned` error. `ReadState::check_access` can add
other rules. An always-zero register needs no state if the
definition selects zero for its reads and guards its writes.

## Byte order

`Endianness::byte_position` is the one definition of byte order. Loads, stores,
the Z3 model and stored instructions all use it. Give the Z3 checker the order
with `Z3EquivalenceManager::with_data_endianness`.

`bits_from_bytes` and `bytes_from_bits` convert between stored bytes and
instruction bits, which are listed from the most significant. `word_to_bits`
gives the bits of an integer. A machine can use different orders for data and
for instructions.

## Program counter

Effects describe PC writes and have no fallthrough rule. `execute` treats the
PC as an ordinary register and never advances it. `step` keeps the address of
the next instruction in the PC register. During the instruction, PC reads
return that address plus `read_offset`, which is 8 for ARM state because its
definitions assume PC+8, and 0 for RISC-V. Without a PC write, `step` adds
`instruction_bytes`. It does not check the alignment or mode bits of a target.

`Runner::step` applies the same rules to a `Machine`:

1. The address must be a multiple of `instruction_alignment`. A misaligned
   target is therefore reported when it is reached, not by the jump.
2. The instruction is decoded by trying every size that the ISA has. A match of
   two sizes is an error, and so is none. The size sets the fallthrough address.
3. Every PC read gives the instruction's own address plus `pc_read_offset`. This
   includes an instruction in a delay slot.

### Delay slots

`delay_slots` is the number of instructions after a control transfer that run
before it takes effect. `delay_slot_exceptions` gives another number for the
instructions it names. Zero, one and two are supported. For example, OpenRISC
1000 jumps have one slot but `l.rfe` has none, and a Lanai branch has one but a
load into the PC has two.

`PreparedInstruction::delay_slots` gives the number for a decoded instruction.
It is zero if the encoding is not a control transfer, so an exception for a load
affects only loads into the PC.

- A control transfer is an instruction whose encoding names the PC as a
  destination, or which writes the PC. A conditional branch is one even when it
  is not taken or never can be, and the instructions after it are still in delay
  slots. Define branches separately from other instructions, because a guard on
  the opcode does not tell them apart here.
- The condition and target are computed before the slots run. The transfer's
  other writes, such as a link register, commit before the slots too, so a slot
  sees them and may replace them.
- A control transfer in any delay slot is an error, taken or not.
- Until the last slot has run, the PC register holds the address of the next slot
  and `Runner::in_delay_slot` is true.
- An instruction that computes its destination register from state, finds the PC
  and would have slots is an error, because its encoding does not show them.

Nothing adjusts a return address. A call's effect computes it from the PC that
it reads. To return after the slots, it must give its own address plus the sizes
of the call and of its slots. With 4-byte instructions and one slot that is
PC - `pc_read_offset` + 8. This matches `l.jal` in the OpenRISC 1000 manual,
which links the address of the delay slot plus 4.

## Validation

`Machine::validate` checks the machine name, instruction sizes and alignment,
delay slots and the names of their exceptions, register identifiers and widths,
unique names and form conditions. It then compares every pair of forms and
refuses two that can match the same bytes, including a shorter instruction that
is a prefix of a longer one. An undefined case needs a reason. The error names both forms and gives a pattern that
they share. Whether one instruction is a prefix of another depends on
`instruction_endianness`. It does not check the assembly syntax or the effects.

## Division

`UnsignedDivide` and `UnsignedRemainder` follow SMT-LIB `bvudiv` and `bvurem`.
A zero divisor yields all ones and the dividend, which also matches RISC-V
`DIVU` and `REMU`. `riscv_signed_divide` and `riscv_signed_remainder` build
`DIV` and `REM` from them:

| Case | Quotient | Remainder |
|---|---|---|
| Zero divisor | -1 | Dividend |
| Minimum / -1 | Minimum | 0 |
| Otherwise | Rounded toward zero | Takes the dividend's sign |

An ISA with other rules, such as Arm `SDIV` with zero, must select its own
result for those operands.

## Tests

`cargo test -p isa-spec evaluator` checks errors, commits and PC handling,
and compares with Z3. The comparison covers every operator at eight widths from
1 to 128 bits on edge and random operands, plus four-instruction sequences with
state reads, guards and wrapping addresses, in both byte orders. The Z3 checker
compares straight-line code. It does not model fallthrough, delay slots or
alignment errors.

`cargo test -p isa-spec --test machine` runs toy ISAs with 2-byte and 4-byte
instructions in both byte orders. It covers stepping, delay slots and faults,
and compares overlap detection with an exhaustive search. Each RV32IM
instruction and one ARM `BL` also run through `Runner`. OpenRISC and
Lanai run through it in their own tests.

### Comparison with QEMU

`scripts/qemu-fixtures.sh` runs random instructions of every RV32IM and ARM form
in QEMU's user mode and in the evaluator. A signal handler sets all registers,
the flags and the PC, and the memory after the instruction is not executable
code, so the next signal shows every register, every changed byte and where a
jump landed. The states often have limits, equal values and addresses that the
instruction can use. The script fails if a form differs.

Each form has 200 runs, except seven for `mvn` and `mvns` of a constant into the
PC, whose result is rarely an address that can be compared. They have 56 to 184.
At most half of the runs of a form have no effect, such as those with a false
condition. Every form has at least 53 runs with one, except `fence` and `fence.tso`, which
have none that a program can see. The script prints these numbers.

Some runs of each form are recorded in `tests/data/qemu.txt` of the ISA's crate.
`cargo test --test qemu` repeats them without QEMU. It also removes or inverts
one effect of each instruction at a time. For each form in the assembly syntax,
some recorded run must notice it, if one has this effect. For example, a register
that no recorded `ldm` loads is no failure. Another check needs a recorded run
with an effect for each form, and one without if some recorded word of the form
only has effects under a condition. So each conditional branch is taken once and
once not. A test removes all runs of one of these two kinds, and the check must
then report every branch and every form with a condition.

What this comparison cannot show:

- `fence` and `fence.tso` only have to leave registers and memory alone. Their
  order of accesses is not visible to one program.
- A load into `x0` is left out. RISC-V still makes the access, which can fault,
  but in our definitions it reads nothing.
- 126 ARM forms copy the SPSR to the CPSR, see below.
- ARM's `t` forms are only compared in user mode, where they are like the others.
  `swp` is compared without its lock of the bus.
- A jump is only compared if its target is a multiple of 4. The others are not
  allowed, or start Thumb code.
- A jump to an address where QEMU may keep other memory is left out: 0x40000000
  to 0x7fffffff, and from 0xffff0000.
- Cases that the manual does not define are left out. With ARM, the script drew
  272,854 of them, all for `ldm` and `stm`: the base register is updated and also
  loaded (203,471), it is stored but not first (69,070), or the addresses run
  over the top (313). RV32IM has none.
- `muls`, `mlas` and the long multiplications with `s` give some flags a
  meaningless value. Our definitions leave these flags alone, and so does QEMU.
  This says nothing about a real processor.

#### ARM forms that copy the SPSR

These are the data processing instructions with `s` that write the PC. They
return from exceptions, so they need a processor mode that has an SPSR. In User
mode, the ARM Architecture Reference Manual calls them UNPREDICTABLE, because
that mode has none (section A2.5 and each instruction in A4). QEMU's user mode
runs programs in User mode.

QEMU 11.2 refuses 26 of them with an illegal instruction signal (SIGILL) at their
own address. If the condition of a `_COND` form is false, it goes on with the next
instruction, as ours does. This is the same with the SA-1110, ARM926, Cortex-A15
and `max`. It was tried once by hand with each of them, and is not part of the
script: one word of each of the 13 instructions below, without a condition, with
a true one and with a false one. Nothing of these forms is compared:

| Forms | Instruction |
|---|---|
| `SUBS_I_PC`, `SUBS_I_PC_COND` | `subs pc, rn, #n` |
| `SUBS_IR_PC`, `SUBS_IR_PC_COND` | The same, with the constant's rotation written out |
| `SUBS_R_PC`, `SUBS_R_PC_COND` | `subs pc, rn, rm` |
| `SUBS_RRX_PC`, `SUBS_RRX_PC_COND` | `subs pc, rn, rm, rrx` |
| `SUBS_RSI_PC`, `SUBS_RSI_PC_COND` | `subs pc, rn, rm, lsl #n`, and the other shifts |
| `MOVS_I_PC`, `MOVS_I_PC_COND` | `movs pc, #n` |
| `MOVS_IR_PC`, `MOVS_IR_PC_COND` | The same, with the constant's rotation written out |
| `MOVS_R_PC`, `MOVS_R_PC_COND` | `movs pc, rm` |
| `RRXS_PC`, `RRXS_PC_COND` | `rrxs pc, rm` |
| `LSLS_I_PC`, `LSLS_I_PC_COND` | `lsls pc, rm, #n` |
| `LSRS_I_PC`, `LSRS_I_PC_COND` | `lsrs pc, rm, #n` |
| `ASRS_I_PC`, `ASRS_I_PC_COND` | `asrs pc, rm, #n` |
| `RORS_I_PC`, `RORS_I_PC_COND` | `rors pc, rm, #n` |

The other 100 forms are those of `rsb`, `add`, `adc`, `sbc`, `rsc`, `and`, `eor`,
`orr`, `bic` and `mvn`, each with the same five operands, and with and without a
condition. QEMU jumps to their result, which is compared. It also sets the flags
of the result, where our definitions leave the flags alone and the syntax table
says that the copy is not described. So the flags are not compared.

OpenRISC has a comparison of its own, `scripts/or1k-fixtures.py`, because it
needs GNU's assembler and has delay slots.

`cargo test -p isa-spec division` checks the signed rules over all 4-bit inputs
and proves them for all 8-bit inputs. Constant folding in `Expr::collapse` shares its arithmetic with the
evaluator, so Z3 is the independent check.
