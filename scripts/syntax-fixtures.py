#!/usr/bin/env python3
"""Record how llvm-mc assembles and prints instructions, as an oracle for the
assembly syntax tables.

Usage: scripts/syntax-fixtures.py [output directory]

Writes one `WORD | INPUT | PRINTED | PRINTED WITHOUT ALIASES` record for each
instruction, with random operands. The operand templates here are written from
the manuals, not taken from the tables, so that they check them. Needs llvm-mc.
"""
import pathlib, random, re, sys

from fixtures import ROOT, run, write


def number(low, high, step=1):
    """Often a limit or a small value, since those have their own aliases."""
    special = [low, high - high % step, *(v for v in (-1, 0, 1, 255) if low <= v <= high and v % step == 0)]
    return lambda rng: str(rng.choice(special) if rng.random() < 0.4 else rng.randrange(low, high + 1, step))


def choice(names):
    return lambda rng: rng.choice(names)


# ABI register names, with the ones that have aliases more often.
RV_REGISTERS = ["zero", "ra"] * 4 + ("zero ra sp gp tp t0 t1 t2 s0 s1 a0 a1 a2 a3 a4 a5 a6 a7 "
                                     "s2 s3 s4 s5 s6 s7 s8 s9 s10 s11 t3 t4 t5 t6").split()
RV_SETS = ["".join(c for c, bit in zip("iorw", (8, 4, 2, 1)) if n & bit) or "0" for n in range(16)]

TARGETS = {
    "isa-riscv": {
        "flags": ["-triple=riscv32", "-mattr=+m"],
        "big_endian": False,
        "operands": {
            "r": choice(RV_REGISTERS), "i": number(-2048, 2047), "s": number(0, 31), "u": number(0, 0xFFFFF),
            "b": number(-4096, 4095, 2), "j": number(-(1 << 20), (1 << 20) - 1, 2), "f": choice(RV_SETS),
        },
        "templates": {
            "add sub sll slt sltu xor srl sra or and mul mulh mulhsu mulhu div divu rem remu sgt sgtu": "{r}, {r}, {r}",
            "addi slti sltiu xori ori andi": "{r}, {r}, {i}",
            "slli srli srai": "{r}, {r}, {s}",
            "lb lh lw lbu lhu sb sh sw jalr": "{r}, {i}({r})",
            "beq bne blt bge bltu bgeu bgt ble bgtu bleu": "{r}, {r}, {b}",
            "beqz bnez blez bgez bltz bgtz": "{r}, {b}",
            "lui auipc": "{r}, {u}",
            "li": "{r}, {i}",
            "jal": "{r}, {j}",
            "j jal": "{j}",
            "mv not neg zext.b seqz snez sltz sgtz jalr": "{r}, {r}",
            "jr jalr": "{r}",
            "jr jalr ": "{i}({r})",
            "fence": "{f}, {f}",
            "fence nop ret pause fence.tso ecall ebreak": "",
        },
        "samples": 12,
    },
}


def instructions(text):
    """Each instruction with single spaces, without directives."""
    lines = (" ".join(l.split()) for l in text.splitlines())
    return [l for l in lines if l and not l.startswith(".")]


def records(target):
    rng = random.Random(7)
    inputs = dict.fromkeys(
        f"{name} {re.sub('{(.)}', lambda m: target['operands'][m[1]](rng), operands)}".strip()
        for names, operands in target["templates"].items() for name in names.split() for _ in range(target["samples"]))
    assembly = "\n".join(inputs)
    encodings = [bytes(int(b, 16) for b in found.split(",")) for found in re.findall(
        r"encoding: \[([^\]]*)\]", run("llvm-mc", *target["flags"], "-show-encoding", input=assembly))]
    code = "\n".join(" ".join(f"{b:#04x}" for b in e) for e in encodings)
    printed = [instructions(run("llvm-mc", *target["flags"], "-disassemble", *options, input=code))
               for options in ([], ["-M", "no-aliases"])]
    for text, encoding, *shown in zip(inputs, encodings, *printed, strict=True):
        word = int.from_bytes(encoding, "big" if target["big_endian"] else "little")
        yield " | ".join([f"{word:0{2 * len(encoding)}x}", text, *shown])


def main():
    for crate, target in TARGETS.items():
        out = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "crates" / crate / "tests/data"
        out.mkdir(exist_ok=True)
        write(out / "syntax.txt", "llvm-mc", target["flags"], __file__, list(records(target)))


main()
