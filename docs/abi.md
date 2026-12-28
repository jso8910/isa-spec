# ABIs

An ISA specification says what instructions do. An ABI says how separately compiled code cooperates. `isa_abi::Abi` holds that as data:

| Part | Contents |
|---|---|
| `registers` | Assembly names and aliases. Whether each register is reserved, caller-saved or callee-saved. The stack pointer, return address (a register or a stack offset on entry), frame pointer and zero register. |
| `data` | Sizes and alignments of C types, and the signedness of `char` and `wchar_t` |
| `stack_alignment` | Alignment at every call |
| `call` | Argument and result registers, and the few rules that differ between ABIs |
| `elf` | Machine number, flags, where addends are stored, and relocations |

The definitions are `isa_riscv::abi::ilp32()` and `isa_arm::abi::aapcs32()`.

## Adding an ABI

1. Build an `Abi` value in the ISA's crate.
2. Call `abi.validate(&isa)`. It requires a role for every register, including condition flags, and rejects contradictions such as a callee-saved argument register.
3. Test it against an independent compiler if one exists.

## Argument placement

`Abi::assign` returns the location of every word of a call's result and arguments:

1. A result too large for the result registers is written to memory. Its address becomes the first argument.
2. An argument above the by-reference limit is replaced by a pointer.
3. An argument aligned to two words starts at an even register, if the ABI asks for that.
4. An argument takes registers while any remain. The rest of it goes on the stack.

## Relocations

A relocation computes a value from a symbol, an addend and its own address, and records whether it uses the data or instruction byte order from `isa_spec::machine::Machine`. Each patch edits a 1-, 2-, or 4-byte word. `Relocation::apply` takes the byte order, checks the value's range (`Wrapping`, `Signed`, `Unsigned`, or `SignedOrUnsigned`) and alignment, then stores its bits into the patched bytes. The caller computes the value. `Relocation::data` builds 1-, 2-, and 4-byte data relocations (narrow fields accept `SignedOrUnsigned`; 4-byte fields wrap).

## Limits

- Integer registers only, and a stack that grows downwards. Byte order lives in `isa_spec::machine::Machine`.
- No Thumb interworking, linker relaxation, position-independent code or thread-local storage.
- C only. C++ passes some classes by reference whatever their size.
- Each ABI is trusted input. It is tested against other tools, not proved.

## Tests

`cargo test -p isa-abi` compares both ABIs with recorded output from Clang and LLD 23.1.7: random argument lists, variadic calls, results, preserved registers, type sizes, ELF headers and linked relocations. Reserved registers are checked against the documents by hand. It also covers big-endian 1-, 2-, and 4-byte patches, relocation range bounds and error atomicity, stack return address alignment, and invalid patch rejection. Not compared: variadic structures, values of 16-byte alignment, and structures of odd size or alignment as arguments, except for their effect on later arguments.

Run `scripts/abi-fixtures.py` to record the data again.
