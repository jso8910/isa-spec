#!/usr/bin/env python3
"""Record which ARMv4T multiplications the GNU assembler warns about because two
registers are the same, as an oracle for that restriction in `isa-arm`. llvm-mc
accepts them all.

Usage: scripts/arm-register-fixtures.py [output directory]

Each line is `WORD | STATEMENT | WARNINGS`, with `-` for none. Needs
arm-none-eabi-as and arm-none-eabi-objcopy.
"""
import itertools, pathlib, re, struct, subprocess, sys, tempfile

from fixtures import ROOT, run, write

REGISTERS = ["r0", "r5", "r12"]
OPERANDS = {"mul": 3, "mla": 4, "umull": 4, "umlal": 4, "smull": 4, "smlal": 4}
FLAGS = ["-march=armv4t"]


def main():
    output = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "crates/isa-arm/tests/data"
    statements = [f"{name} {', '.join(registers)}" for name, count in OPERANDS.items()
                  for registers in itertools.product(REGISTERS, repeat=count)]
    with tempfile.TemporaryDirectory() as scratch:
        source, object, code = (pathlib.Path(scratch) / name for name in ("a.s", "a.o", "a.bin"))
        source.write_text("\n".join(statements) + "\n")
        messages = subprocess.run(["arm-none-eabi-as", *FLAGS, "-o", object, source],
                                  check=True, capture_output=True, text=True).stderr
        run("arm-none-eabi-objcopy", "-O", "binary", "-j", ".text", object, code)
        words = [word for word, in struct.iter_unpack("<I", code.read_bytes())]
    assert len(words) == len(statements)
    warnings = {}
    for line in messages.splitlines()[1:]:
        number, warning = re.fullmatch(r".*a\.s:(\d+): Warning: (.*)", line).groups()
        warnings.setdefault(int(number), []).append(warning)
    records = [f"{word:08x} | {statement} | {'; '.join(warnings.get(number, ['-']))}"
               for number, (word, statement) in enumerate(zip(words, statements), 1)]
    write(output / "equal-registers.txt", "arm-none-eabi-as", FLAGS, __file__, records)


main()
