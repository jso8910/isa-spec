#!/usr/bin/env python3
"""Record how Clang and LLD apply each ABI, as an oracle for isa-abi.

Usage: scripts/abi-fixtures.py [output directory]

Compiles small C functions and reads argument locations from the assembly.
Unrecognized output is an error, never skipped. Needs clang, ld.lld and the
llvm-* tools. Line formats are described in crates/isa-abi/tests/abi.rs.
"""
import pathlib, random, re, sys, tempfile

from fixtures import ROOT, run, write

TARGETS = {
    "ilp32": ["--target=riscv32-unknown-elf", "-march=rv32im", "-mabi=ilp32"],
    "aapcs32": ["--target=arm-none-eabi", "-mcpu=arm7tdmi", "-marm", "-mfloat-abi=soft"],
    "lanai": ["--target=lanai"],
}
SCALARS = {"i8": "signed char", "u8": "unsigned char", "i16": "short", "u16": "unsigned short",
           "i32": "int", "i64": "long long"}
SIZE = {"i8": 1, "u8": 1, "i16": 2, "u16": 2, "i32": 4, "i64": 8}
# Structures by size and alignment. Words are read only from aligned ones.
STRUCTS = ["s1a1", "s3a1", "s5a1", "s6a2", "s4a4", "s8a4", "s12a4", "s20a4", "s8a8", "s16a8", "s24a8"]
ELEMENT = {1: "char", 2: "short", 4: "int", 8: "long long"}


def shape(t):
    if t in SIZE:
        return SIZE[t], SIZE[t]
    return tuple(map(int, re.fullmatch(r"s(\d+)a(\d+)", t).groups()))


def ctype(t):
    return SCALARS.get(t, f"struct {t}")


def prelude():
    return "".join(f"struct {t} {{ {ELEMENT[a]} m[{s // a}]; }};\n"
                   for t in STRUCTS for s, a in [shape(t)])


def compile_c(target, source, *flags):
    return run("clang", *TARGETS[target], "-Os", "-fomit-frame-pointer", "-fno-strict-aliasing",
               "-fno-verbose-asm", "-x", "c", *flags, "-o", "-", "-", input=source)


def functions(asm):
    """Instructions of each function, without labels, directives or comments."""
    bodies, name = {}, None
    for line in asm.splitlines():
        line = re.sub(r"\s*!.*", "", line)
        label = re.fullmatch(r"(\w+):", line)
        if label:
            name = bodies.setdefault(label[1], [])
        elif name is not None and re.match(r"\s+[a-z]", line):
            name.append(" ".join(line.replace(",", ", ").split()))
    return bodies


# How functions return and where, their stack pointer, and moves and loads.
READS = {
    "ilp32": (["ret"], "a0", "sp", r"mv (?P<to>\w+), (?P<from>\w+)",
              r"l[bhw]u? (?P<to>\w+), (?P<offset>-?\d+)\((?P<base>\w+)\)"),
    "aapcs32": (["bx lr"], "r0", "sp", r"mov (?P<to>\w+), (?P<from>\w+)",
                r"ldrs?[bh]? (?P<to>\w+), \[(?P<base>\w+)(?:, #(?P<offset>-?\d+))?\]"),
    # The frame pointer is the stack pointer before the call pushed the return
    # address.
    "lanai": (["ld -4[%fp], %pc", "add %fp, 0x0, %sp", "ld -8[%fp], %fp"], "rv", "fp",
              r"or %(?P<from>\w+), 0x0, %(?P<to>\w+)",
              r"u?ld(?:\.[bh])? (?P<offset>-?\d+)\[%(?P<base>\w+)\], %(?P<to>\w+)"),
}
LANAI_FRAME = ["st %fp, [--%sp]", "add %sp, 0x8, %fp", "sub %sp, 0x8, %sp"]


def location(target, body, word):
    """Where a function that returns one argument word found it."""
    ret, first, sp, move, load = READS[target]
    if target == "lanai":
        assert body[:3] == LANAI_FRAME, body
        body = body[3:]
    assert body[-len(ret):] == ret, body
    body = body[:-len(ret)]
    if not body:
        return f"reg {first}"
    if len(body) == 1 and (m := re.fullmatch(move, body[0])) and m["to"] == first:
        return f"reg {m['from']}"
    loads = [re.fullmatch(load, i) for i in body]
    assert all(loads), body
    loads = [(m["to"], int(m["offset"] or 0), m["base"]) for m in loads]
    if len(loads) == 1 and loads[0][2] == sp:
        return f"stack {loads[0][1]}"
    # A word loaded through a pointer argument.
    assert target != "aapcs32" and loads[-1][1] == 4 * word, body
    if len(loads) == 1:
        return f"ref reg {loads[0][2]}"
    assert len(loads) == 2 and loads[0][2] == sp and loads[0][0] == loads[1][2], body
    return f"ref stack {loads[0][1]}"


def arguments(target, rng):
    cases, source = [], prelude()
    for _ in range(250):
        types = [rng.choice([*SCALARS, "i32", "i64", *STRUCTS]) for _ in range(rng.randint(1, 12))]
        for index, t in enumerate(types):
            size, align = shape(t)
            # Lanai functions extend narrow numbers from registers again, so the
            # location is not all of the function.
            if align < 4 and (t not in SIZE or target == "lanai"):
                continue
            for word in range(max(1, size // 4)):
                # Words are counted in the order of their addresses.
                shift = 32 * (max(1, size // 4) - 1 - word if target == "lanai" else word)
                value = f"(int)(x{index} >> {shift})" if t in SIZE else f"((int *)&x{index})[{word}]"
                parameters = ", ".join(f"{ctype(p)} x{i}" for i, p in enumerate(types))
                source += f"int f{len(cases)}({parameters}) {{ return {value}; }}\n"
                cases.append((types, index, word))
    bodies = functions(compile_c(target, source, "-S"))
    for n, (types, index, word) in enumerate(cases):
        yield f"arg {' '.join(types)} | {index} {word} | {location(target, bodies[f'f{n}'], word)}"


def calls(target, rng):
    """Variadic calls: which register or stack slot receives each word."""
    cases, source = [], "void g(int, ...);\n"
    for n in range(120):
        types = ["i32"] + [rng.choice(["i32", "i64"]) for _ in range(rng.randint(1, 10))]
        words, values = 0, []
        for t in types:
            values.append(f"{words + 1}" if t == "i32" else f"0x{words + 2:x}{words + 1:08x}LL")
            words += SIZE[t] // 4
        source += f"void f{n}(void) {{ g({', '.join(values)}); }}\n"
        cases.append((types, words))
    bodies = functions(compile_c(target, source, "-S"))
    for n, (types, words) in enumerate(cases):
        found = simulate(bodies[f"f{n}"])
        yield f"call {' '.join(types)} | {', '.join(found[w + 1] for w in range(words))}"


def simulate(body):
    """Follows constants up to the call. Keys are the constants 1, 2, ..."""
    registers, stack = {}, {}
    for i in body:
        op, _, rest = i.partition(" ")
        if op in ("call", "tail", "bl", "b"):
            break
        a = [x.strip() for x in re.split(r",(?![^{]*\})", rest)]
        if op in ("li", "mov") and re.fullmatch(r"#?\d+", a[1]):
            registers[a[0]] = int(a[1].lstrip("#"))
        elif op in ("mv", "mov"):
            registers[a[0]] = registers[a[1]]
        elif op == "sw":
            offset, base = re.fullmatch(r"(\d+)\((\w+)\)", a[1]).groups()
            assert base == "sp", i
            stack[int(offset)] = registers.get(a[0])
        elif op == "str":
            m = re.fullmatch(r"\[sp(?:, #(\d+))?\]", ", ".join(a[1:]))
            stack[int(m[1] or 0)] = registers[a[0]]
        elif op in ("stm", "stmib"):
            assert a[0] == "sp", i
            for k, r in enumerate(re.findall(r"\w+", a[1])):
                stack[4 * k + 4 * (op == "stmib")] = registers[r]
        else:
            assert (op in ("addi", "sub", "push")) and ("sp" in i or op == "push"), i
    abi = [r for r in registers if re.fullmatch(r"a[0-7]|r[0-3]", r)]
    found = {v: f"stack {k}" for k, v in stack.items() if v}
    for r in abi:
        found.setdefault(registers[r], f"reg {r}")
    return found


def results(target):
    types = [*SCALARS, *STRUCTS]
    source = prelude() + "".join(f"{ctype(t)} f{n}({ctype(t)} *p) {{ return *p; }}\n" for n, t in enumerate(types))
    ir = compile_c(target, source, "-S", "-emit-llvm")
    for n, t in enumerate(types):
        define = re.search(rf"^define .*@f{n}\(.*$", ir, re.M)[0]
        yield f"result {t} | {'indirect' if 'sret' in define else 'direct'}"


def saved(target):
    """Registers that a function restores after clobbering them."""
    names = [f"x{i}" for i in range(5, 32)] if target == "ilp32" else [f"r{i}" for i in range(13)]
    source = "".join(f'void f{n}(void) {{ __asm__ volatile("" ::: "{r}"); }}\n' for n, r in enumerate(names))
    # Memory accesses here can only be saves.
    for n, body in enumerate(functions(compile_c(target, source, "-S")).values()):
        restores = any(re.match(r"sw|str|push|stm", i) for i in body)
        yield f"preserved {names[n]} | {'callee' if restores else 'caller'}"


def vectors(target):
    cases = [(e, n) for e in ["char", "short", "int", "long long", "float", "double"] for n in [2, 4, 8, 16]]
    source = "".join(f"typedef {e} v{i} __attribute__((vector_size({n} * sizeof({e})))); int a{i} = _Alignof(v{i});\n"
                     for i, (e, n) in enumerate(cases))
    ir = compile_c(target, source, "-S", "-emit-llvm")
    for i, (e, n) in enumerate(cases):
        yield f"vector {e.replace(' ', '_')} {n} | {re.search(rf'^@a{i} = .*global i32 (\d+)', ir, re.M)[1]}"


def facts(target, scratch):
    macros = dict(re.findall(r"#define (\w+) (.*)", compile_c(target, "", "-dM", "-E")))
    for name in ["SHORT", "INT", "LONG", "LONG_LONG", "POINTER", "FLOAT", "DOUBLE", "LONG_DOUBLE", "WCHAR_T"]:
        c = {"POINTER": "void *", "WCHAR_T": "__WCHAR_TYPE__"}.get(name, name.lower().replace("_", " "))
        align = re.search(r"= .*constant i32 (\d+)|= .*global i32 (\d+)",
                          compile_c(target, f"unsigned a = _Alignof({c});", "-S", "-emit-llvm"))
        yield f"type {name.lower()} | {macros[f'__SIZEOF_{name}__']} {align[1] or align[2]}"
    yield f"fact char_signed | {int('__CHAR_UNSIGNED__' not in macros)}"
    yield f"fact wchar_signed | {int('__WCHAR_UNSIGNED__' not in macros)}"
    yield f"fact max_align | {macros['__BIGGEST_ALIGNMENT__']}"
    layout = re.search(r'datalayout = "(.*)"', compile_c(target, "", "-S", "-emit-llvm"))[1]
    yield f"fact stack_alignment | {int(re.search(r'-S(\d+)', layout)[1]) // 8}"
    path = scratch / "empty.o"
    run("clang", *TARGETS[target], "-c", "-x", "c", "-o", path, "-", input="int x;")
    header = path.read_bytes()
    order = "big" if target == "lanai" else "little"
    yield f"fact machine | {int.from_bytes(header[18:20], order)}"
    yield f"fact flags | {int.from_bytes(header[36:40], order)}"


ASSEMBLY = {
    # Clang turns a branch to an undefined symbol into a branch around a jump,
    # so this one needs an explicit relocation.
    "ilp32": """.reloc ., R_RISCV_BRANCH, target; beq x5, x6, .
jal x1, target
call target
lui x5, %hi(target)
addi x5, x5, %lo(target)
sw x6, %lo(target)(x5)
1: auipc x5, %pcrel_hi(target)
addi x5, x5, %pcrel_lo(1b)
sw x6, %pcrel_lo(1b)(x5)
.word target
""",
    "aapcs32": "bl target\nb target\nblne target\n.word target\n.word target - .\n",
}


def relocations(target, scratch, rng):
    # Displacements reach each branch's range, and cross the low-part boundary.
    reach = 4000 if target == "ilp32" else 0xFFF000
    step = 2 if target == "ilp32" else 4
    displacements = [-reach, -2048, 2048, 2044, reach] + [rng.randrange(-reach, reach) for _ in range(35)]
    base = 0x4000000
    source, obj, elf = scratch / "r.s", scratch / "r.o", scratch / "r.elf"
    source.write_text(".globl _start\n.type _start, %function\n_start:\n" + ASSEMBLY[target])
    assembler = ["clang", *TARGETS[target], "-c", *(["-mno-relax"] if target == "ilp32" else [])]
    run(*assembler, source, "-o", obj)
    section = lambda f: bytes.fromhex("".join(
        re.sub(r"\s", "", l.split("  ")[0].split(None, 1)[1][:35])
        for l in run("llvm-objdump", "-s", "-j", ".text", f).splitlines() if re.match(r" [0-9a-f]+ [0-9a-f]{8}", l)))
    before = section(obj)
    # The low byte of the info field is the relocation number.
    found = re.findall(r"^([0-9a-f]{8})\s+[0-9a-f]{6}([0-9a-f]{2})\s+(R_\w+)", run("llvm-readelf", "-r", obj), re.M)
    records = [(offset, name) for offset, _, name in found]
    yield from sorted({f"number {name} | {int(number, 16)}" for _, number, name in found})
    yield f"fact addend_in_record | {int('.rela.text' in run('llvm-readelf', '-S', obj))}"
    assert len(records) == ASSEMBLY[target].count("\n"), records
    for displacement in displacements:
        symbol = base + displacement // step * step
        run("ld.lld", "--no-relax", f"-Ttext={base:#x}", f"--defsym=target={symbol:#x}", obj, "-o", elf)
        after, high = section(elf), None
        for offset, name in records:
            offset = int(offset, 16)
            size = 8 if name == "R_RISCV_CALL_PLT" else 4
            place_address = base + offset
            if "PCREL_LO12" in name:
                value = high
            elif name in ("R_RISCV_32", "R_RISCV_HI20", "R_RISCV_LO12_I", "R_RISCV_LO12_S", "R_ARM_ABS32"):
                value = symbol
            else:
                lead = 8 if name in ("R_ARM_CALL", "R_ARM_JUMP24") else 0
                value = symbol - place_address - lead
            if "PCREL_HI20" in name:
                high = value
            yield (f"reloc {name} {value} | {before[offset:offset + size].hex()} "
                   f"{after[offset:offset + size].hex()}")


def main():
    out = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "crates/isa-abi/tests/data"
    for target, flags in TARGETS.items():
        rng = random.Random(7)
        with tempfile.TemporaryDirectory() as scratch:
            scratch = pathlib.Path(scratch)
            records = [*facts(target, scratch), *results(target), *arguments(target, rng)]
            # LLD has no Lanai target, and isa-lanai explains how variadic calls
            # differ. Every function there saves only its frame pointer.
            if target == "aapcs32":
                records += vectors(target)
            if target != "lanai":
                records += [*saved(target), *calls(target, rng), *relocations(target, scratch, rng)]
        write(out / f"{target}.txt", "clang", flags, __file__, records)


main()
