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

`b` and `bl` have no restriction. `swi`, `mrs`, `msr`, the coprocessor instructions, and `ldm` and `stm` with `^` are not in the specification.

