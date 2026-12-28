#!/usr/bin/env python3
"""Record how llvm-mc assembles and prints instructions, as an oracle for the
assembly syntax tables.

Usage: scripts/syntax-fixtures.py [output directory]

Writes `syntax.txt` for each ISA, in a directory with the crate's name if an
output directory is given. Each line is a record of one instruction with random
operands, `WORD | INPUT | PRINTED | PRINTED WITHOUT ALIASES`. The last part is
missing if llvm-mc cannot leave out the aliases, and INPUT is `-` if it refuses
to assemble the instruction. The operand templates here are written from the
manuals, not taken from the tables, so that they check them. Needs llvm-mc.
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

ARM_REGISTERS = [f"r{n}" for n in range(13)] + ["sp", "lr"]
ARM_CONDITIONS = "eq ne hs lo mi pl vs vc hi ls ge lt gt le".split()


def rotated(signed):
    """An 8-bit value rotated right by an even number of bits."""
    def draw(rng):
        value, rotation = rng.randrange(256), rng.randrange(0, 32, 2)
        value = (value >> rotation | value << 32 - rotation) & 0xFFFFFFFF
        return str(value - (1 << 32) if signed and value >> 31 else value)
    return draw


def explicit_rotation(rng):
    """The low two bits are clear, so rotating by two bits less also works."""
    return f"#{rng.randrange(0, 256, 4)}, #{rng.randrange(2, 32, 2)}"


def arm_shift(rng):
    kind = rng.choice(["lsl", "lsr", "asr", "ror"])
    return f"{kind} #{rng.choice([1, 31 if kind in ('lsl', 'ror') else 32, rng.randrange(2, 31)])}"


def arm_offset(limit):
    offset = number(-limit, limit)
    return lambda rng: "-0" if rng.random() < 0.1 else offset(rng)


def arm_list(rng):
    """At least two registers in ascending order."""
    return ", ".join(sorted(rng.sample(ARM_REGISTERS, rng.randrange(2, 9)), key=ARM_REGISTERS.index))


def arm(names, *flags):
    """Each mnemonic with each suffix, both always and with a condition."""
    return " ".join(f"{name}{s}{c}" for name in names.split() for s in flags or [""] for c in ("", "{c}"))


def arm_templates():
    """Pairs of mnemonics and operands. A third part, True, marks forms with the
    destination PC that llvm-mc refuses for some mnemonics."""
    alu = "and eor sub rsb add adc sbc rsc orr bic"
    for second in ["{p}", "#{i}", "{x}", "{p}, {s}", "{p}, rrx", "{r}, {k} {r}"]:
        by_register = "{k}" in second
        # llvm-mc turns an `add` of the PC and an explicit rotation into `adr`,
        # and refuses the PC with a shift by a register.
        first = "{r}, " if by_register or second == "{x}" else "{p}, "
        yield arm(alu, "", "s"), "{r}, " + first + second
        yield arm("tst teq cmp cmn"), first + second
        yield arm("mvn", "", "s"), "{r}, " + second
        yield arm(alu, "", "s"), "pc, " + first + second, by_register
        yield arm("mvn", "", "s"), "pc, " + second, by_register
    # UAL writes `mov` with a shift as the shift.
    for names, others in [
            ("mov", ["{p}", "{x}"]), ("rrx", ["{p}"]), ("lsl ror", ["{p}, #{1}"]), ("lsr asr", ["{p}, #{2}"])]:
        for other in others:
            for rd in ["{r}", "pc"]:
                yield arm(names, "", "s"), f"{rd}, {other}"
    yield arm("mov", "", "s"), "{r}, #{i}"
    yield arm("mov", "", "s"), "pc, #{u}"
    yield arm("lsl lsr asr ror", "", "s"), "{r}, {r}, {r}"
    yield arm("lsl lsr asr ror", "", "s"), "pc, {r}, {r}", True

    modes = ["[{r}, %s]", "[{r}, %s]!", "[{r}], %s", "[pc, %s]"]
    for stores, loads, offsets in [
            ("str strb", "ldr ldrb", ["#{o}", "{g}{r}{z}", "{g}{r}, rrx"]),
            ("strh", "ldrh ldrsb ldrsh", ["#{h}", "{g}{r}"])]:
        # Zero has its own spelling. llvm-mc crashes on `ldrsb r0, [pc]`.
        for offset in [*offsets, "#0"]:
            for mode in modes:
                yield arm(f"{stores} {loads}"), "{r}, " + mode % offset
                yield arm(loads), "pc, " + mode % offset, "ldrb" in loads
            if "ldrb" in loads:
                yield arm("strt strbt ldrt ldrbt"), "{r}, [{r}], " + offset
                yield arm("ldrt ldrbt"), "pc, [{r}], " + offset

    for base in ["{r}", "{r}!"]:
        yield arm("ldm stm", "", "ib", "da", "db"), base + ", {{l}}"
        yield arm("ldm", "", "ib", "da", "db"), base + ", {{l}, pc}"
        yield arm("ldm stm"), base + ", {{r}}"
    yield arm("push pop"), "{{l}}"
    yield arm("push pop"), "{{r}}"
    yield arm("pop"), "{{l}, pc}"
    yield arm("pop"), "{pc}"
    yield arm("ldm stmdb"), "sp!, {{r}}"

    yield arm("mul", "", "s"), "{r}, {r}, {r}"
    yield arm("mla umull umlal smull smlal", "", "s"), "{r}, {r}, {r}, {r}"
    yield arm("swp swpb"), "{r}, {r}, [{r}]"
    yield " ".join(f"b{c}" for c in ["", *ARM_CONDITIONS]) + " bl bl{c}", "#{b}"
    yield arm("bx"), "{p}"
    yield "nop", ""


LANAI_REGISTERS = "%r3 %sp %fp %r6 %r7 %rv %r9 %rr1 %rr2 %rca %r18 %r31".split()
LANAI_CONDITIONS = "ugt ule ult uge ne eq vc vs pl mi ge lt gt le".split()


def lanai_constant(other_half):
    """A constant in either half of a word."""
    half = number(0, 0xFFFF)
    return lambda rng: str(rng.choice([int(half(rng)) << 16 | other_half, other_half << 16 | int(half(rng))]))


def lanai_templates():
    alu = "add addc sub subb or xor"
    both = lambda names: " ".join(f"{name} {name}.f" for name in names.split())
    for register in ["{r}", "%r0", "%r1", "%pc"]:
        yield both(alu), f"{{r}}, {{k}}, {register}"
        yield both(alu), f"{register}, {{k}}, {{r}}"
        yield both("and"), f"{{r}}, {{a}}, {register}"
        yield both("sh sha"), f"{{r}}, {{s}}, {register}"
        yield both(alu + " and sh sha"), f"{{r}}, {{r}}, {register}"
        yield both(alu + " and sh sha"), f"{register}, {{r}}, {{r}}"
        yield "sel.t sel.f sel.{c} sel.{c}", f"{{r}}, {{r}}, {register}"
        yield "popc leadz trailz", f"{{r}}, {register}"
        yield "st sf s{c} s{c}", register
        yield "mov", f"{{l}}, {register}"
    for op in f"{alu} and sh sha".split():
        yield f"{op}.{{c}} {op}.f.{{c}}", "{r}, {r}, {r}"
    yield "mov", "{o}, {r}"
    yield "mov", "{r}, {r}"
    yield "mov", "{r}, %pc"
    yield "bt", "{r}"
    yield "nop", ""
    yield " ".join(f"b{c}" for c in ["t", "f", *LANAI_CONDITIONS]), "{b}"

    # The index, or the offset, is not zero. Without one, LLVM writes no update.
    indexed = ["[{r} %s {n}]", "[*{r} %s {n}]", "[{r}* %s {n}]", "[{r} %s %%r0]"]
    for sizes, offset, operations in [
            ("", "{i}", ["{x}", "{y}"]), (".h", "{j}", ["{x}"]), (".b", "{j}", ["{x}"])]:
        addresses = [mode % operation for mode in indexed for operation in operations]
        addresses += [f"{offset}[{{r}}]", f"{offset}[*{{r}}]", f"{offset}[{{r}}*]", "0[{r}]"]
        addresses += ["[++{r}]", "[--{r}]", "[{r}++]", "[{r}--]"]
        for address in addresses:
            # LLVM writes `uld` with a constant offset as `ld`.
            loads = f"ld{sizes}" if not sizes and "x" not in address and "y" not in address else f"ld{sizes} uld{sizes}"
            yield loads, address + ", {r}"
            yield loads, address + ", %pc"
            yield f"st{sizes}", "{r}, " + address
    yield "ld", "[{w}], {r}"
    yield "ld", "[{w}], %pc"
    yield "st", "{r}, [{w}]"


def nonzero(draw):
    return lambda rng: next(text for text in iter(lambda: draw(rng), None) if text != "0")


TARGETS = {
    "isa-lanai": {
        "flags": ["-triple=lanai"],
        "print_flags": [[]],
        "big_endian": True,
        "operands": {
            "r": choice(LANAI_REGISTERS), "n": choice([*LANAI_REGISTERS, "%r1", "%pc"]),
            "c": choice(LANAI_CONDITIONS), "k": lanai_constant(0), "a": lanai_constant(0xFFFF),
            # `and %r1, 0xffff...` is a `mov`.
            "o": lambda rng: str(0xFFFF0000 | rng.randrange(1 << 16)),
            # LLVM uses `add` or `and` instead if a half is all zeros or ones.
            "l": lambda rng: str(rng.randrange(1, 32) << 16 | rng.randrange(1, 0xFFFF)),
            "s": number(-31, 31), "b": number(0, (1 << 25) - 1, 4),
            "i": nonzero(number(-(1 << 15), (1 << 15) - 1)), "j": nonzero(number(-512, 511)),
            "w": number(0, (1 << 21) - 1, 4),
            "x": choice("add addc sub subb and or xor".split()), "y": choice(["sh", "sha"]),
        },
        "templates": list(lanai_templates()),
        "samples": 3,
    },
    "isa-riscv": {
        "flags": ["-triple=riscv32", "-mattr=+m"],
        "print_flags": [[], ["-M", "no-aliases"]],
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
        }.items(),
        "samples": 12,
    },
    "isa-arm": {
        "flags": ["-triple=armv4t-none-eabi"],
        # Without this, LLVM's disassembler has no multiplies.
        "print_flags": [["-mattr=+v6"]],
        "big_endian": False,
        "operands": {
            "r": choice(ARM_REGISTERS), "p": choice([*ARM_REGISTERS, "pc"]), "l": arm_list,
            "c": choice(ARM_CONDITIONS), "i": rotated(True), "u": rotated(False), "x": explicit_rotation,
            "s": arm_shift, "z": lambda rng: rng.choice(["", ", " + arm_shift(rng)]),
            "k": choice(["lsl", "lsr", "asr", "ror"]), "1": number(1, 31), "2": number(1, 32),
            "o": arm_offset(4095), "h": arm_offset(255), "g": choice(["", "-"]),
            "b": number(-(1 << 25), (1 << 25) - 1, 4),
        },
        # llvm-mc refuses many instructions that use one register twice.
        "distinct": "r",
        "templates": list(arm_templates()),
        "samples": 2,
    },
}


def instructions(text):
    """Each instruction with single spaces, without directives."""
    lines = (" ".join(l.split()) for l in text.splitlines())
    return [l for l in lines if l and not l.startswith(".")]


def fill(template, target, rng):
    """Replaces each `{x}` by a random operand."""
    used = set()

    def operand(match):
        text = None
        while text is None or text in used:
            text = target["operands"][match[1]](rng)
        if match[1] in target.get("distinct", ""):
            used.add(text)
        return text
    return re.sub("{(.)}", operand, template).strip()


def records(target):
    rng = random.Random(7)
    # Each text, and whether llvm-mc refuses its destination, the PC.
    inputs = dict(
        (fill(f"{name} {operands}", target, rng), any(refused))
        for names, operands, *refused in target["templates"] for name in names.split()
        for _ in range(target["samples"]))
    # Assembles those with a free register instead, and puts the PC in below.
    assembly = "\n".join(
        text.replace("pc", next(r for r in ARM_REGISTERS if r not in text), 1) if refused else text
        for text, refused in inputs.items())
    encodings = [bytes(int(b, 16) for b in found.split(",")) for found in re.findall(
        r"encoding: \[([^\]]*)\]", run("llvm-mc", *target["flags"], "-show-encoding", input=assembly))]
    order = "big" if target["big_endian"] else "little"
    encodings = [(int.from_bytes(e, order) | 0xF000).to_bytes(4, order) if refused else e
                 for e, refused in zip(encodings, inputs.values(), strict=True)]
    code = "\n".join(" ".join(f"{b:#04x}" for b in e) for e in encodings)
    printed = [instructions(run("llvm-mc", *target["flags"], "-disassemble", *options, input=code))
               for options in target["print_flags"]]
    for (text, refused), encoding, *shown in zip(inputs.items(), encodings, *printed, strict=True):
        word = int.from_bytes(encoding, order)
        yield " | ".join([f"{word:0{2 * len(encoding)}x}", "-" if refused else text, *shown])


def main():
    for crate, target in TARGETS.items():
        out = pathlib.Path(sys.argv[1]) / crate if len(sys.argv) > 1 else ROOT / "crates" / crate / "tests/data"
        out.mkdir(parents=True, exist_ok=True)
        write(out / "syntax.txt", "llvm-mc", target["flags"], __file__, list(records(target)))


main()
