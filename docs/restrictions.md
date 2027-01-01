# Restrictions on operands

A manual can forbid registers that the encoding has room for, or call the result unpredictable. A tool that tries every instruction would find these, so each specification must exclude them. This page lists every such restriction, with its source and how the specification has it.

| In the specification | Meaning |
|---|---|
| Not an instruction | `when` of the form excludes these words. `decode`, `encode` and `is_encoding` refuse them. |
| No syntax | A gap in the syntax table. The word decodes, but no assembly form has it. |
| Undefined case | `undefined_if` of the form names a condition on values. The word decodes and runs, but a proof must show that [the condition is false](evaluator.md#undefined-cases). |

## ARM7TDMI

Sources: "DS" is the data sheet, ARM DDI 0029E. `crates/isa-arm/tests/decode.rs` compares the specification with a second reading of the manual, for every choice of the restricted registers, and with the recorded messages of the GNU assembler.

| Instruction | Restriction | Source | In the specification |
|---|---|---|---|
| All | The condition 1111 is reserved | DS 4-5 | Not an instruction |
| `bx` | Not the PC | DS 4-6 | Not an instruction |
| Data processing, shift by a register | Rs is not the PC | DS 4-12 | Not an instruction |
| `tst`, `teq`, `cmp`, `cmn` | Rd is 0. Rd = PC is the old `teqp`. | DS 4-16 | Not an instruction |
| `mov`, `mvn` | The unused Rn is 0 | Encoding of assemblers, DS 4-11 | Not an instruction |
| `mul`, `mla` | Rd differs from Rm, and no register is the PC | DS 4-24 | Not an instruction |
| `mul` | The unused Rn is 0 | DS 4-23 | No syntax |
| `umull`, `umlal`, `smull`, `smlal` | RdHi, RdLo and Rm all differ, and no register is the PC | DS 4-25 | Not an instruction |
| Loads and stores | Rm is not the PC. No write-back if Rn is the PC. | DS 4-31, 4-37 | Not an instruction |
| `ldr`, `ldrb`, `str`, `strb`, post-indexed | Rm differs from Rn | DS 4-31 | Not an instruction |
| Halfwords and signed bytes | No signed stores | DS 4-36 | Not an instruction |
| Halfwords and signed bytes, post-indexed | The write-back bit is 0 | DS 4-35 | No syntax |
| `ldm`, `stm` | The list is not empty, and Rn is not the PC | DS 4-40, 4-44 | Not an instruction |
| `swp` | No register is the PC | DS 4-48 | Not an instruction |

### From the ARM Architecture Reference Manual

ARM DDI 0100I ("ARM" below) calls more cases unpredictable, some of which the data sheet defines or does not mention. Both manuals count here, and the stricter one wins.

This was approved on 29 December 2026. `docs/decisions.md` in verified-backend records it under "What the manuals leave open", like the other choices on this page.

| Instruction | Restriction | Source | In the specification |
|---|---|---|---|
| Data processing, shift by a register | Rd, Rn and Rm are not the PC either. The data sheet defines Rn and Rm (DS 4-16). | ARM A5-10, A5-12, A5-14, A5-16 | Not an instruction |
| Loads and stores of one register | With write-back, Rn differs from Rd. The data sheet defines the load (DS 10-8). | ARM A4-45, A4-47, A4-55, A4-57, A4-59, A4-61, A4-194, A4-196, A4-205, A4-207 | Not an instruction |
| Loads and stores of one register | With write-back, Rm differs from Rn | ARM A5-25, A5-27, A5-32, A5-38, A5-40 | Not an instruction |
| `ldrb`, `ldrh`, `ldrsb`, `ldrsh`, `ldrt`, `ldrbt` | Rd is not the PC | ARM A4-46, A4-48, A4-54, A4-56, A4-58, A4-60 | Not an instruction |
| `strb`, `strbt`, `strh` | Rd is not the PC. The data sheet defines `strh` (DS 4-37). | ARM A4-195, A4-197, A4-204 | Not an instruction |
| `swp` | Rn differs from Rd and Rm | ARM A4-213, A4-215 | Not an instruction |
| `str`, `strt`, `stm` | The PC is not stored. The data sheet defines the value, the address plus 12 (DS 4-31, 4-44). In the other manual, each implementation chooses 8 or 12. | ARM A2-9, A4-190, A4-194 | Not an instruction |

So `push {sp}` and `pop {sp}`, which are a `str` and a `ldr` with write-back, are not instructions either.

The next three are undefined cases:

| Instruction | Restriction | Source | In the specification |
|---|---|---|---|
| `ldm` | With write-back, the list does not contain the base. The data sheet defines it (DS 4-44). | ARM A4-37 | Undefined case |
| `stm` | With write-back, the list does not contain the base, or the base is its lowest register. The data sheet defines the rest (DS 4-44). | ARM A4-190 | Undefined case |
| `ldm`, `stm` | The words do not go on at address 0 after the last word of memory. Ending exactly at the top is fine. The data sheet does not mention it. | ARM A2-31 | Undefined case |

The encoding alone decides the first two, so they could be no instructions instead. But no predicate of a form can say that a list contains the register of another field.

### Allowed, but not fully defined

| Instruction | Case | Here |
|---|---|---|
| `muls`, `mlas` | The carry flag gets a meaningless value (DS 4-24, ARM A4-67, A4-81) | [Marked](syntax.md#the-table) as an effect that the ISA does not describe |
| `umulls`, `umlals`, `smulls`, `smlals` | The carry and overflow flags get meaningless values (DS 4-26, ARM A4-147) | The same |
| `movs pc` and all others that set flags with Rd = PC | They also copy the SPSR to the CPSR. In a mode without an SPSR, this is unpredictable (DS 4-16, ARM A4-7). | [Marked](syntax.md#the-table) as an effect that the ISA does not describe |
| `bx`, `ldr`, `ldm`, and data processing such as `mov pc` and `add pc` | A new PC with a low bit set enters Thumb state or is unpredictable (ARM A2-38, A4-20, A4-45) | The evaluator reports a misaligned PC. No condition on operands can exclude it. |
| `b`, `bl` | A target outside the address space is unpredictable (ARM A4-11) | Wraps around |
| All | After the instruction at the last word of memory, going on at address 0 is unpredictable (ARM A2-31) | Wraps around. This is about where a program is, not about one instruction. |
| Loads and stores | A misaligned address rotates the loaded value, or is unpredictable (DS 4-29, 4-36) | `Machine::strict_alignment` refuses it |

`b` and `bl` have no other restriction. `swi`, `mrs`, `msr`, the coprocessor instructions, and `ldm` and `stm` with `^` are not in the specification.


## OpenRISC 1000

Source: the architecture manual, version 1.4.

| Instruction | Restriction | Source | In the specification |
|---|---|---|---|
| `l.div`, `l.divu` | The divisor is not 0 | p. 55, 56 | Undefined case |
| `l.div` | Not `i32::MIN / -1`. The manual does not mention it. | p. 55 | Undefined case |
| `l.jalr` | rB is not r9 | p. 67 | Not an instruction |

Allowed, but not fully defined:

- `l.nop K` can have a meaning in a simulator (p. 93). `l.nop 1` ends a run of some. Here it does nothing, but the assembly form for every K other than 0 is marked with `side_effects`.
- `r0` is zero by software convention only. Here it is an ordinary register.
- Instructions of class II are optional, for example `l.div`, `l.ror` and `l.cmov`. Here all are there.
- An instruction in a delay slot must not change what the jump reads (section 6.3.1). This forbids a pair of instructions, so no single form can exclude it. The evaluator does not notice it: it computes the condition and the target before the slot runs. **Whoever fills delay slots must respect the rule.** The same section forbids instructions there that always cause an exception, such as `l.sys`, which is not in the specification.
- A memory operand at the top of the address space goes on at address 0 (section 3.1). The manual defines this, and so does the evaluator.

## Lanai

Source: the instruction set document, by section.

| Instruction | Restriction | Source | In the specification |
|---|---|---|---|
| `sh`, `sha` with a constant | The amount is from -31 to 31 | "RI" | Not an instruction |
| `sh`, `sha` with a register, also in an address | The value of Rs2 is from -31 to 31, even if the condition of the instruction is false. The manual makes no exception for that. | `sh` and `sha` in the list of instructions | Undefined case |
| `popc`, `leadz`, `trailz` | F is 0. The manual does not say how they set the flags. LLVM does not know them with F = 1, so they have no syntax either. | "Population Count" and the two before | Undefined case |
| RR other than `select`, to `%pc` | The condition is "always" | "RR" | Not an instruction |
| RR, RRM | No reserved `JJJJJ` and `YL` | "RR", "RRM" | Not an instruction |
| Stores | No register is `%pc` | "Instruction Interpretation" | Not an instruction |
| Loads that update their base | Rd is not Rs1. The manual does not say which value wins. | None | Not an instruction |
| Loads that update their base, with two registers as the address | Rd is not Rs2. The manual writes `RDEST <- mem(SRC1 OP2 SRC2)` and then `SRC1 <- SRC1 OP2 SRC2`, without saying whether the second uses the loaded value. This includes `r0` and `r1`, where it would not matter. | None | Not an instruction |
| Loads that update their base | Rs1 is not `%pc`. The manual does not mention such a jump. | None | Not an instruction |
| Stores that update their base | Rd is not Rs1, as in `st %r5, 4[*%r5]`. The manual does not say clearly whether the old or the new value is stored. | None | Not an instruction |

The manual contradicts itself about the amount of a register shift:

- "RR": "Specifically, bits 31 and 4..0 of Rs2 are concatenated to form a 6-bit signed integer, which is interpreted as in the RI instruction." Then only -32 is undefined.
- `sh` and `sha`: "IF(31>=SRC2>=0) ... ELSE IF(0>SRC2>=-31) ... ELSE result undefined". Then 32 and 0x100 are undefined too.

The specification takes the second for what is undefined, because it is stricter, and the first for the value that the effects assume.

It also contradicts itself about `subb`. The specification takes `a + ~b + C` from "RI". The list of instructions says `SRC1 - SRC2 + C`, which is one more. LLVM's `LanaiInstrInfo.td` agrees with "RI": it uses `sub.f` for `subc` and `subb` for `sube`, its two halves of a longer subtraction. A test subtracts 64-bit numbers with both.

Allowed, but not fully defined:

- RR instructions other than `select` that set flags (F is 1) and whose condition is false. Nothing we have says clearly whether the flags change then. So the flags that the instruction would write [are unknown](evaluator.md#unknown-values) afterwards: `Z`, `N`, `V` and, except for `and`, `or` and `xor`, `C`. This holds for `add`, `addc`, `sub`, `subb`, `and`, `or`, `xor`, `sh` and `sha`.
- `%pc` is undefined in a delay slot ("Instruction Interpretation"). No condition on operands can exclude it. `Runner` gives the address of the instruction itself.

## RV32IM

The manual restricts no registers, and defines division by zero and the overflow of a signed division. The only cases without a definition here are misaligned loads and stores, which the environment decides. `isa_riscv::machine()` refuses them.
