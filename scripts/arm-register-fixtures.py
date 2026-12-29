#!/usr/bin/env python3
"""Record which registers the GNU assembler warns about or refuses in ARMv4T
instructions, as an oracle for the restrictions in `isa-arm`. llvm-mc accepts
most of them.

Usage: scripts/arm-register-fixtures.py [output directory]

Each line is `WORD | STATEMENT | MESSAGES`, with `-` for no message. Needs
arm-none-eabi-as and arm-none-eabi-objcopy.
"""
import itertools, pathlib, re, struct, subprocess, sys, tempfile

from fixtures import ROOT, run, write

REGISTERS = ["r0", "r5", "pc"]
FLAGS = ["-march=armv4t"]
# Statements with a place for each register, and the lowest bit of each one's
# field, from the figures in chapter 4 of ARM DDI 0029E.
TEMPLATES = [
    ("bx {}", [0]),
    ("mul {}, {}, {}", [16, 0, 8]),
    ("mla {}, {}, {}, {}", [16, 0, 8, 12]),
    *((f"{name} {{}}, {{}}, {{}}, {{}}", [12, 16, 0, 8]) for name in ["umull", "umlal", "smull", "smlal"]),
    ("swp {}, {}, [{}]", [12, 0, 16]),
    ("swpb {}, {}, [{}]", [12, 0, 16]),
    ("add {}, {}, {}, lsl {}", [12, 16, 0, 8]),
    ("cmp {}, {}, ror {}", [16, 0, 8]),
    ("movs {}, {}, asr {}", [12, 0, 8]),
    ("add {}, {}, {}, lsl #3", [12, 16, 0]),
    *((f"{name} {{}}, {address}", places)
      for name in ["ldr", "ldrb", "str", "strb", "ldrh", "ldrsb", "ldrsh", "strh"]
      for address, places in [
          ("[{}, #4]", [12, 16]), ("[{}, #4]!", [12, 16]), ("[{}], #4", [12, 16]),
          ("[{}, {}]", [12, 16, 0]), ("[{}, -{}]!", [12, 16, 0]), ("[{}], {}", [12, 16, 0])]),
    *((f"{name} {{}}, {address}", places) for name in ["ldrt", "ldrbt", "strt", "strbt"]
      for address, places in [("[{}], #4", [12, 16]), ("[{}], {}", [12, 16, 0])]),
    *((f"{name}{mode} {{}}{mark}, {{{{{list}}}}}", [16])
      for name in ["ldm", "stm"] for mode in ["ia", "db"] for mark in ["", "!"]
      for list in ["r0", "r5", "r0, r5", "r5, r6", "r5, pc"]),
]


def assemble(statements):
    """The words, or None if there is an error, and the messages of each statement."""
    with tempfile.TemporaryDirectory() as scratch:
        source, object, code = (pathlib.Path(scratch) / name for name in ("a.s", "a.o", "a.bin"))
        source.write_text("\n".join(statements) + "\n")
        result = subprocess.run(["arm-none-eabi-as", *FLAGS, "-o", object, source], capture_output=True, text=True)
        messages = [[] for _ in statements]
        for number, message in re.findall(r"a\.s:(\d+): (.*)", result.stderr):
            messages[int(number) - 1].append(message.split(" -- ")[0])
        if result.returncode:
            return None, messages
        run("arm-none-eabi-objcopy", "-O", "binary", "-j", ".text", object, code)
        words = [word for word, in struct.iter_unpack("<I", code.read_bytes())]
        assert len(words) == len(statements)
        return words, messages


def main():
    output = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "crates/isa-arm/tests/data"
    # Registers that are allowed everywhere tell the other bits of the words.
    allowed = [template.format("r1", "r2", "r3", "r4") for template, _ in TEMPLATES]
    bases, _ = assemble(allowed)
    statements, expected = [], []
    for (template, places), base in zip(TEMPLATES, bases, strict=True):
        assert template.replace("{{", "").count("{}") == len(places)
        for registers in itertools.product(REGISTERS, repeat=len(places)):
            word = base
            for place, register in zip(places, registers):
                number = 15 if register == "pc" else int(register[1:])
                word = word & ~(15 << place) | number << place
            statements.append(template.format(*registers))
            expected.append(word)
    _, messages = assemble(statements)
    # Without the refused ones, the others must be the words expected here.
    accepted = [index for index, found in enumerate(messages) if not any("Error" in m for m in found)]
    words, _ = assemble([statements[index] for index in accepted])
    for index, word in zip(accepted, words, strict=True):
        assert word == expected[index], (statements[index], hex(word), hex(expected[index]))
    records = [f"{word:08x} | {statement} | {'; '.join(found) or '-'}"
               for word, statement, found in zip(expected, statements, messages)]
    write(output / "registers.txt", "arm-none-eabi-as", FLAGS, __file__, records)


main()
