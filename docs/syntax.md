# Assembly syntax

An ISA specification says what an instruction's bits do. A `Syntax` table beside it says how assembly writes them. One table drives encoding, decoding and printing, so tools do not repeat the layouts.

`isa_riscv::syntax::syntax()` is an example.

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
| `PcRelative` | Distance from the instruction to the target | Chosen by the caller, usually a label |
| `SignMagnitude` | The number. `NEGATIVE_ZERO` subtracts zero. | The number, or `-0` |
| `Rotated` | The rotated number | The number |
| `RegisterList` | Mask of register numbers | Names separated by commas |
| `Names` | The encoded value | The name for that value, which may be empty |

`Names` also covers irregular operands. For example, ARM's shift amounts are regular, except that `lsr` and `asr` by 0 mean 32 and `ror` by 0 means `rrx`. A list of all 128 shifts states that exactly.

## Using it

`syntax.resolve(&isa)` checks the table and returns a `ResolvedSyntax`:

- `decode` and `encode` convert between bits and an `AsmInstruction`, which is a form and its operand values. A value that is out of range or misaligned is an error.
- `format` prints an instruction. The caller supplies register names, which belong to the ABI, and the text of branch targets.
- `forms[i].operands[j].bits` gives the instruction bit of every value bit, for generators.
- `forms[i].encodings` gives every encoding of a form as bit patterns.

## What is checked

`syntax.validate(&isa)` performs only the checks. Each error names the form and the problem.

- Every form, field and alias target exists, and fixed values fit the ISA's fields.
- Each field with free bits is either fixed or in exactly one operand. Fields already constant in the ISA may be left out.
- The operand's fields suit its kind. `Register` operands use the ISA's register fields, and other kinds do not.
- The text starts with a mnemonic, uses each operand once, and separates registers and numbers from each other.
- The forms of each instruction do not overlap. With the declared gaps, they cover every encoding that the ISA form's `when` predicate allows. A gap that matches nothing is an error.
- No text can mean two instructions. The check tries every name. It treats two registers, or two numbers, as the same text unless their fields can never hold the same value.

## Limits

- Instructions have at most 64 bits, and operand values at most 32.
- A rotated immediate can have several encodings. Only the canonical one, with the smallest rotation, has text. `validate` counts the others as covered and does not report them, although they are missing from the text. Decoding one is an error that calls it a non-canonical immediate. On ARM they can set the carry flag differently, so printing the plain number would be wrong.
- The check for ambiguous text does not know register names. It misses a name in the table that is spelled like a register or a number.
- `Machine::validate` reports overlaps between two instructions, not this check. `decode` follows `ISA::decode`, which takes the first instruction that matches.
- Text is printed, not parsed.
- Each table is trusted input. It is tested against other tools, not proved.

## RV32IM

The table covers the 47 instructions of `isa_riscv::definitions::isa()`. That ISA leaves out `ecall` and `ebreak`, because their effect depends on the environment. `isa_riscv::syntax::encoding_only()` has their syntax, to add to the table when the ISA includes them. The CSR instructions and `mret` of the machine-mode profile have no syntax yet.

## Tests

- `crates/isa-riscv/tests/syntax.rs` compares the RV32IM table with recorded output from `llvm-mc` 23.1.7, for 883 instructions with random operands. It covers every form and alias. Encodings and text must match, both with and without aliases. One difference is allowed: LLVM prints `auipc zero, N` as `lpad N`, from an extension that RV32IM does not have.
- `crates/isa-spec/tests/syntax.rs` tests each operand kind on all encodings of a small ISA, and each validation error with a table that has that mistake.

Run `scripts/syntax-fixtures.py` to record the data again. To test another ISA that LLVM supports, add its operand templates there.
