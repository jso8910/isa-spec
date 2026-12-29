# Assembly syntax

An ISA specification says what an instruction's bits do. A `Syntax` table beside it says how assembly writes them. One table drives encoding, decoding and printing, so tools do not repeat the layouts.

`isa_riscv::syntax::syntax()` is a short example. `isa_arm::syntax::syntax()` splits grouped instructions into many forms.

## The table

| Part | Contents |
|---|---|
| `forms` | One `AsmForm` for each mnemonic and operand list. It names the ISA form it belongs to, and fixes the fields that select it, such as an opcode. |
| `operands` | Each names its fields, most significant first, and has a kind |
| `aliases` | Other spellings of a form, such as `ret`. The first `preferred` one that applies is printed. |
| `gaps` | Encodings that the ISA allows but assembly cannot write, each with a reason |
| `comment`, `register_prefix`, `immediate_prefix` | Punctuation |

In `text`, `$name` stands for an operand. Write `${name}` inside a word, as in `b${cond} $target`, and `$$` for a dollar sign.

| Operand kind | Value | Text |
|---|---|---|
| `Register` | Register number | Its name |
| `Immediate` | The number, including its low zeros | The number |
| `OnesElsewhere` | An unsigned 32-bit number with ones outside the fields, such as `0xffff1234`. Low zeros become ones too. | The number |
| `PcRelative` | Distance from the instruction to the target | Chosen by the caller, usually a label |
| `SignMagnitude` | The number. `NEGATIVE_ZERO` subtracts zero. | The number, or `-0` |
| `Rotated` | The rotated number, signed or not. Only the smallest rotation that gives it. | The number |
| `ExplicitRotation` | The unscaled fields. Only what `Rotated` leaves out. | Two numbers, the unrotated value and the rotation, as in `#4, #2` |
| `RegisterList` | Mask of register numbers | Names separated by commas |
| `Names` | The encoded value | The name for that value, which may be empty |

`Names` also covers irregular operands. For example, ARM's shift amounts are regular, except that `lsr` and `asr` by 0 mean 32 and `ror` by 0 means `rrx`. A list of all 128 shifts states that exactly.

`except` leaves encodings out of a form when their text would mean something else. If one form writes a constant to the low half of a register and another to the high half, a constant of 0 has the same text in both. The second form excepts it, and a gap says why. A gap can have `except` too, for example for every value of an ignored field but zero.

`side_effects("...")` marks a form that does something the ISA does not describe, such as a memory barrier. The text says what, as the end of a sentence that starts with "it", and tools show it when they refuse the instruction. An ISA without such a mark on any form claims that its effects are complete.

An alias operand is a name, a fixed value or, written `list+`, a register list with at least two registers. ARM's `pop {r0, r1}` needs the last one, because `pop {r0}` means a different instruction.

## Using it

`syntax.resolve(&isa)` checks the table and returns a `ResolvedSyntax`:

- `decode` and `encode` convert between bits and an `AsmInstruction`, which is a form and its operand values. A value that is out of range or misaligned is an error.
- `format` prints an instruction. The caller supplies register names, which belong to the ABI, and the text of branch targets.
- `forms[i].operands[j].bits` gives the instruction bit of every value bit, for generators.
- `forms[i].is_encoding(word)` says whether a word is an instruction of this form. Use it wherever there is a word.
- `forms[i].distinct` lists the pairs of register operands that must differ. No single pattern can say that.
- `forms[i].incomplete_patterns()` is for code that needs bit patterns, such as a generator of tables. They match every encoding of the form, but also words in which registers of `distinct` are equal. These are not instructions, so check `distinct` too.

## What is checked

`syntax.validate(&isa)` performs only the checks. Each error names the form and the problem.

- The text of a side effect is not empty.
- Every form, field and alias target exists, and fixed values fit the ISA's fields.
- Each field with free bits is either fixed or in exactly one operand. Fields already constant in the ISA may be left out.
- The operand's fields suit its kind. `Register` operands use the ISA's register fields, and other kinds do not.
- The text starts with a mnemonic, uses each operand once, and separates registers and numbers from each other.
- The forms of each instruction do not overlap. With the declared gaps, they cover every encoding that the ISA form's `when` predicate allows. A gap that matches nothing is an error.
- Fields that must differ (`fields_differ`) are each a whole register operand, or fixed. An alias that needs equal registers is an error.
- No text can mean two instructions. The check tries every name. It treats two registers, or two numbers, as the same text unless they can never have the same value. For numbers with different layouts it knows this only for `Immediate` and `OnesElsewhere`, and otherwise reports them.

## Limits

- Instructions have at most 64 bits, and operand values at most 32.
- A rotated number can have several encodings. `Rotated` covers the one with the smallest rotation, and `validate` reports the rest as missing unless a form with `ExplicitRotation` or a gap covers them. On ARM they can set the carry flag differently, so printing the plain number would be wrong.
- The check for ambiguous text does not know register names. It misses a name in the table that is spelled like a register or a number.
- `Machine::validate` reports overlaps between two instructions, not this check. `decode` follows `ISA::decode`, which takes the first instruction that matches.
- Text is printed, not parsed.
- Each table is trusted input. It is tested against other tools, not proved.

## RV32IM

The table covers the 47 instructions of `isa_riscv::definitions::isa()`. That ISA leaves out `ecall` and `ebreak`, because their effect depends on the environment. `isa_riscv::syntax::encoding_only()` has their syntax, to add to the table when the ISA includes them. The CSR instructions and `mret` of the machine-mode profile have no syntax yet.

## ARM7TDMI

The table has 1,059 forms for the 23 instructions and 188 ISA forms of `isa_arm::definitions::isa()`, in the unified syntax (UAL) that LLVM prints for `armv4t`. `crates/isa-arm/src/syntax.rs` explains the names of the forms. An instruction has one form that always runs and one that takes the other 14 conditions, except that `b` has a form for each condition.

- Two kinds of encodings are gaps: `mul` with a register in the field it ignores, and post-indexed halfword accesses with the write-back bit. The manual says not to use either.
- Some forms are [marked](#the-table) as having effects that the ISA leaves out. `ldrt` and similar access memory without privileges, flag-setting instructions with the destination PC restore the CPSR, and `swp` locks the bus.
- `_RSI` forms and register offsets never encode `rrx`, so they do not read the carry flag for it. Their effects still mention it, and only the encodings show that it is not used.
- In `mul` and `mla`, Rd differs from Rm. In long multiplies, RdHi, RdLo and Rm all differ. The ISA says so with `fields_differ`, so other encodings are not instructions. A code generator finds the pairs in `forms[i].distinct`.
- The manual also forbids the PC in every multiply. The ISA, and so the table, still allows it. A code generator must leave out the PC itself.
- `bx` to an address with bit 0 set enters Thumb state, which is not modeled. The evaluator reports a misaligned PC.
- `swi`, `mrs`, `msr`, coprocessor instructions and `ldm` or `stm` with `^` are not in the ISA, so they have no syntax.
- Other accepted spellings, such as `ldmfd`, `addcs`, `neg` and `adr`, have no alias.

## Lanai

`crates/isa-lanai/src/syntax.rs` explains the names of the forms. Constants for the low and the high half of a register are separate forms, because `lo` and `hi` relocations need them.

- LLVM's spelling is used where it differs from the manual's. LLVM prints several encodings as `mov` or `bt`, and the table writes those plainly unless the alias has one meaning.
- The gaps are encodings that LLVM does not write: ignored fields that are not zero, additions of 0 to a base, conditions on flag-setting selects and counts, and `brr`. LLVM and the manual disagree about what `bt.r` is relative to.
- The PC is an ordinary destination in most forms. Writing it jumps after one delay slot. Loads into it have two, so they have their own forms, ending in `_PC`.

## Tests

The tests of RV32IM, ARM and Lanai use the checks in `crates/isa-testing`. They compare a table with recorded output from `llvm-mc` 23.1.7, for random operands of every form and alias. They also decode, print and encode random words of every form, and require a different text for each word.

- `crates/isa-arm/tests/syntax.rs` has 2,388 records for ARM, with no allowed difference. LLVM cannot print ARM without aliases. It refuses to assemble some instructions with the destination PC, such as `ldrb pc, [r0]`, so only its disassembler checks those. `crates/isa-arm/tests/decode.rs` compares the multiplications that need different registers with the manual's rule, for every choice of registers, and with recorded warnings of the GNU assembler, because `llvm-mc` accepts them all. Another test compares the names of the forms with the ISA's effects: when they write registers, the PC, memory and flags, and when they read flags.
- `crates/isa-riscv/tests/syntax.rs` has 883 records for RV32IM. Encodings and text must match, both with and without aliases. One difference is allowed: LLVM prints `auipc zero, N` as `lpad N`, from an extension that RV32IM does not have.
- `crates/isa-spec/tests/syntax.rs` tests each operand kind on all encodings of a small ISA, and each validation error with a table that has that mistake.

Run `scripts/syntax-fixtures.py` and `scripts/arm-register-fixtures.py` to record the data again. To test another ISA that LLVM supports, add its operand templates there.
