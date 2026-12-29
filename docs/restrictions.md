# Restrictions on operands

A manual can forbid registers that the encoding has room for, or call the result unpredictable. A tool that tries every instruction would find these, so each specification must exclude them. This page lists every such restriction, with its source and how the specification has it.

| In the specification | Meaning |
|---|---|
| Not an instruction | `when` of the form excludes these words. `decode`, `encode` and `is_encoding` refuse them. |
| No syntax | A gap in the syntax table. The word decodes, but no assembly form has it. |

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

**This is a provisional choice. The designer has not confirmed it (Q43 in `docs/questions.md` of verified-backend).** To undo it, revert the commit that added this section.

| Instruction | Restriction | Source | In the specification |
|---|---|---|---|
| Data processing, shift by a register | Rd, Rn and Rm are not the PC either. The data sheet defines Rn and Rm (DS 4-16). | ARM A5-10, A5-12, A5-14, A5-16 | Not an instruction |
| Loads and stores of one register | With write-back, Rn differs from Rd. The data sheet defines the load (DS 10-8). | ARM A4-45, A4-47, A4-55, A4-57, A4-59, A4-61, A4-194, A4-196, A4-205, A4-207 | Not an instruction |
| Loads and stores of one register | With write-back, Rm differs from Rn | ARM A5-25, A5-27, A5-32, A5-38, A5-40 | Not an instruction |
| `ldrb`, `ldrh`, `ldrsb`, `ldrsh`, `ldrt`, `ldrbt` | Rd is not the PC | ARM A4-46, A4-48, A4-54, A4-56, A4-58, A4-60 | Not an instruction |
| `strb`, `strbt`, `strh` | Rd is not the PC. The data sheet defines `strh` (DS 4-37). | ARM A4-195, A4-197, A4-204 | Not an instruction |
| `swp` | Rn differs from Rd and Rm | ARM A4-213, A4-215 | Not an instruction |

So `push {sp}` and `pop {sp}`, which are a `str` and a `ldr` with write-back, are not instructions either.

### Allowed, but not fully defined

| Instruction | Case | Here |
|---|---|---|
| `str`, `strt`, `stm` | The stored PC is the address plus 12 (DS 4-31, 4-44), but implementation-defined in ARM A2-9 | Plus 12 |
| `bx`, `ldr`, `ldm` | A new PC with a low bit set enters Thumb state or is unpredictable (ARM A4-20, A4-45) | The evaluator reports a misaligned PC. No condition on operands can exclude it. |
| `b`, `bl` | A target outside the address space is unpredictable (ARM A4-11) | Wraps around |

`b` and `bl` have no other restriction. `swi`, `mrs`, `msr`, the coprocessor instructions, and `ldm` and `stm` with `^` are not in the specification.

