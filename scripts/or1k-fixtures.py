#!/usr/bin/env python3
"""Record OpenRISC 1000 encodings from GNU binutils and execution results from QEMU.

Usage:
    scripts/or1k-fixtures.py [--mode all|encodings|qemu] [output_dir]

Needs or1k-elf-as, or1k-elf-ld, or1k-elf-objcopy, or1k-elf-nm, and qemu-or1k.
Unrecognized tool output is an error, never skipped.
"""
import argparse
import dataclasses
import pathlib
import random
import re
import struct
import tempfile

from fixture_util import REPO_ROOT, run, tool_version, write_records

TEXT_BASE = 0x00100000

# Page-aligned symbols used to resolve `l.adrp` at positive, zero and negative offsets.
ADRP_SYMBOLS = [
    ("adrp_same", 0x00100000),
    ("adrp_pos1", 0x00102000),
    ("adrp_neg1", 0x000fe000),
    ("adrp_pos_far", 0x01234000),
    ("adrp_neg_far", 0x00002000),
    ("adrp_high", 0x7ffe0000),
]

ALU_RRR = [
    "l.add", "l.addc", "l.sub", "l.and", "l.or", "l.xor",
    "l.cmov", "l.mul", "l.mulu", "l.div", "l.divu",
]
SHIFT_RRR = ["l.sll", "l.srl", "l.sra", "l.ror"]
SHIFT_IMM = ["l.slli", "l.srli", "l.srai", "l.rori"]
ALU_SIMM = ["l.addi", "l.addic", "l.xori", "l.muli"]
ALU_UIMM = ["l.andi", "l.ori"]
EXTEND_RR = ["l.exths", "l.extbs", "l.exthz", "l.extbz", "l.extws", "l.extwz", "l.ff1", "l.fl1"]
SF_REG = [
    "l.sfeq", "l.sfne", "l.sfgtu", "l.sfgeu", "l.sfltu", "l.sfleu",
    "l.sfgts", "l.sfges", "l.sflts", "l.sfles",
]
SF_IMM = [f"{name}i" for name in SF_REG]
LOADS = [
    ("l.lwz", 4), ("l.lws", 4), ("l.lbz", 1), ("l.lbs", 1), ("l.lhz", 2), ("l.lhs", 2),
]
STORES = [("l.sw", 4), ("l.sb", 1), ("l.sh", 2)]
PC_REL_BRANCHES = ["l.j", "l.jal", "l.bnf", "l.bf"]
REG_JUMPS = ["l.jr", "l.jalr"]

# r9 before each branch, to show whether the instruction links.
LR_IN = 0x13579bdf

EDGES_32 = [
    0x00000000, 0x00000001, 0x00000002, 0x0000001f, 0x00000020,
    0x00007fff, 0x00008000, 0x0000ffff, 0x00010000,
    0x7fffffff, 0x80000000, 0x80000001, 0xffff8000, 0xfffffffe, 0xffffffff,
]
EDGES_SIMM16 = [-32768, -2048, -1, 0, 1, 7, 2047, 2048, 32767]
EDGES_UIMM16 = [0, 1, 0x00ff, 0x7fff, 0x8000, 0xffff]


def parse_nm(text):
    """Parse `or1k-elf-nm -n` output strictly into {name: addr}."""
    symbols = {}
    for line in text.splitlines():
        if not line.strip():
            continue
        m = re.fullmatch(r"([0-9a-fA-F]{8})\s+[A-Za-z]\s+(\S+)", line.strip())
        if not m:
            raise RuntimeError(f"unrecognized nm output line: {line!r}")
        symbols[m[2]] = int(m[1], 16)
    return symbols


def defsym_flags():
    return [f"--defsym={name}={addr:#x}" for name, addr in ADRP_SYMBOLS]


def assemble_and_link(asm, scratch, tools, stem="prog"):
    """Assemble, link at TEXT_BASE, and return (elf_path, text_bytes, symbols)."""
    src = scratch / f"{stem}.s"
    obj = scratch / f"{stem}.o"
    elf = scratch / f"{stem}.elf"
    raw = scratch / f"{stem}.bin"
    src.write_text(asm)
    run(tools["as"], "-o", obj, src)
    run(tools["ld"], "-static", f"-Ttext={TEXT_BASE:#x}", "-e", "_start",
        *defsym_flags(), "-o", elf, obj)
    run(tools["objcopy"], "-O", "binary", "-j", ".text", elf, raw)
    symbols = parse_nm(run(tools["nm"], "-n", elf))
    if "_text_start" not in symbols:
        raise RuntimeError("_text_start missing from linked ELF")
    return elf, raw.read_bytes(), symbols


def word_at(text_bytes, text_start, addr):
    offset = addr - text_start
    if offset < 0 or offset + 4 > len(text_bytes) or offset % 4 != 0:
        raise RuntimeError(f"address {addr:#x} out of .text range (start {text_start:#x})")
    return struct.unpack(">I", text_bytes[offset:offset + 4])[0]


# ---------------------------------------------------------------------------
# Mode 1: Encodings oracle (or1k-elf-as + or1k-elf-ld + or1k-elf-objcopy)
# ---------------------------------------------------------------------------

def generate_encodings(scratch, tools, rng):
    """Assemble random operands for every ORBIS32 instruction in one pass."""
    reg = lambda: f"r{rng.randrange(32)}"
    reg_no_r9 = lambda: f"r{rng.choice([i for i in range(32) if i != 9])}"
    simm16 = lambda: rng.randint(-32768, 32767)
    uimm16 = lambda: rng.randint(0, 65535)

    lines = [".text", ".globl _start", "_text_start:", "_start:"]
    entries = []  # (word_index, asm_text)
    idx = 0

    def emit(asm_text, is_branch=False):
        nonlocal idx
        lines.append(f"    {asm_text}")
        entries.append((idx, asm_text))
        idx += 1
        if is_branch:
            # Fill the delay slot so gas emits no branch-in-delay-slot warnings.
            lines.append("    l.nop 0")
            idx += 1

    # 3-register ALU and shifts
    for op in ALU_RRR + SHIFT_RRR:
        for _ in range(8):
            emit(f"{op} {reg()}, {reg()}, {reg()}")

    # Immediate shifts and rotate
    for op in SHIFT_IMM:
        for shamt in [0, 1, 15, 31, *(rng.randrange(32) for _ in range(4))]:
            emit(f"{op} {reg()}, {reg()}, {shamt}")

    # Signed-immediate ALU
    for op in ALU_SIMM:
        for imm in [-32768, -1, 0, 32767, *(simm16() for _ in range(4))]:
            emit(f"{op} {reg()}, {reg()}, {imm}")

    # Unsigned-immediate ALU
    for op in ALU_UIMM:
        for imm in [0, 0x7fff, 0x8000, 0xffff, *(uimm16() for _ in range(4))]:
            emit(f"{op} {reg()}, {reg()}, {imm}")

    # l.movhi
    for imm in [0, 1, 0x8000, 0xffff, *(uimm16() for _ in range(4))]:
        emit(f"l.movhi {reg()}, {imm}")

    # l.adrp (resolved via linker symbols)
    for sym, _ in ADRP_SYMBOLS:
        emit(f"l.adrp {reg()}, {sym}")
    for _ in range(2):
        emit(f"l.adrp {reg()}, {rng.choice(ADRP_SYMBOLS)[0]}")

    # Extends and bit search
    for op in EXTEND_RR:
        for _ in range(8):
            emit(f"{op} {reg()}, {reg()}")

    # Register and immediate compares
    for op in SF_REG:
        for _ in range(8):
            emit(f"{op} {reg()}, {reg()}")
    for op in SF_IMM:
        for imm in [-32768, -1, 0, 32767, *(simm16() for _ in range(4))]:
            emit(f"{op} {reg()}, {imm}")

    # Loads and stores (signed 16-bit displacement, split on stores)
    for op, _ in LOADS:
        for imm in [-32768, -1, 0, 32767, *(simm16() for _ in range(4))]:
            emit(f"{op} {reg()}, {imm}({reg()})")
    for op, _ in STORES:
        for imm in [-32768, -2048, -1, 0, 2047, 2048, 32767, simm16()]:
            emit(f"{op} {imm}({reg()}), {reg()}")

    # PC-relative branches and jumps (byte offsets, multiples of 4)
    branch_offsets = [-256, -4, 0, 4, 8, 1024]
    for op in PC_REL_BRANCHES:
        for off in branch_offsets + [rng.randrange(-8192, 8192, 4) for _ in range(2)]:
            sign = "+" if off >= 0 else "-"
            emit(f"{op} . {sign} {abs(off)}", is_branch=True)

    # Register jumps (manual 5.3 p. 67 forbids r9 on l.jalr)
    for op in REG_JUMPS:
        pick = reg_no_r9 if op == "l.jalr" else reg
        for _ in range(8):
            emit(f"{op} {pick()}", is_branch=True)

    # l.nop
    for imm in [0, 1, 0x8000, 0xffff, *(uimm16() for _ in range(4))]:
        emit(f"l.nop {imm}")

    _, text_bytes, symbols = assemble_and_link("\n".join(lines) + "\n", scratch, tools, "enc")
    if len(text_bytes) != 4 * idx:
        raise RuntimeError(f"expected {4 * idx} bytes of .text, got {len(text_bytes)}")

    text_start = symbols["_text_start"]
    return [
        f"{asm_text} | {word_at(text_bytes, text_start, text_start + 4 * word_idx):08x}"
        for word_idx, asm_text in entries
    ]


# ---------------------------------------------------------------------------
# Mode 2: Execution oracle (qemu-or1k Linux user mode)
# ---------------------------------------------------------------------------

def emit_load_u32(reg, val):
    val &= 0xffffffff
    hi, lo = (val >> 16) & 0xffff, val & 0xffff
    if hi == 0:
        return [f"l.ori {reg}, r0, {lo:#x}"]
    if lo == 0:
        return [f"l.movhi {reg}, {hi:#x}"]
    return [f"l.movhi {reg}, {hi:#x}", f"l.ori {reg}, {reg}, {lo:#x}"]


def emit_set_flags(f, cy, ov):
    """Set SR[F], SR[CY], SR[OV] in user mode using only r20 as scratch."""
    lines = ["l.sfeq r0, r0" if f else "l.sfne r0, r0"]
    if (cy, ov) == (0, 0):
        lines.append("l.add r20, r0, r0")
    elif (cy, ov) == (1, 0):
        lines += ["l.addi r20, r0, -1", "l.addi r20, r20, 1"]
    elif (cy, ov) == (0, 1):
        lines += ["l.movhi r20, 0x7fff", "l.ori r20, r20, 0xffff", "l.addi r20, r20, 1"]
    elif (cy, ov) == (1, 1):
        lines += ["l.movhi r20, 0x8000", "l.add r20, r20, r20"]
    else:
        raise ValueError((cy, ov))
    return lines


def flags_str(f, cy, ov):
    return f"{f}{cy}{ov}"


def sr_flags(sr):
    # Manual section 4.6, table 4-4: bit 9 = F, bit 10 = CY, bit 11 = OV.
    return (sr >> 9) & 1, (sr >> 10) & 1, (sr >> 11) & 1


@dataclasses.dataclass
class Operation:
    """One instruction that falls through, on inputs r3, r4, r5, SR flags and mem_slot."""
    name: str
    asm: str
    r3: int
    r4: int  # relative to mem_slot when `memory` is set
    r5: int
    flags: tuple
    memory: tuple | None = None

    def setup(self):
        lines = []
        for offset, word in enumerate(self.memory or (0, 0)):
            lines += [*emit_load_u32("r21", word), f"l.sw {4 * offset}(r18), r21"]
        lines += [*emit_load_u32("r3", self.r3), *emit_load_u32("r4", self.r4)]
        if self.memory:
            lines.append("l.add r4, r4, r18")
        return [*lines, *emit_load_u32("r5", self.r5), *emit_set_flags(*self.flags)]


@dataclasses.dataclass
class Branch:
    """A control transfer with an instruction in its delay slot."""
    name: str
    backward: bool
    flags: tuple


def build_qemu_cases(rng):
    """Construct edge-case and random execution cases covering every instruction."""
    rand32 = lambda: rng.randrange(1 << 32)
    rand_flags = lambda: (rng.randrange(2), rng.randrange(2), rng.randrange(2))
    cases = []

    def add_alu(name, asm, r3, r4, r5, flags):
        cases.append(Operation(name, asm, r3, r4, r5, flags))

    def add_memory(name, asm, offset, imm, r3, r5, memory):
        """Access mem_slot + offset, reached through displacement `imm` from r4."""
        r4 = (offset - imm) & 0xffffffff
        cases.append(Operation(name, asm, r3, r4, r5, rand_flags(), memory))

    # --- 3-register ALU ---
    arith_pairs = [
        (0, 0), (0, 1), (1, 0), (1, 1),
        (0x7fffffff, 0), (0x7fffffff, 1), (0x7fffffff, 0x7fffffff),
        (0x80000000, 0), (0x80000000, 1), (0x80000000, 0x80000000),
        (0x80000000, 0xffffffff), (0xffffffff, 0), (0xffffffff, 1),
        (0xffffffff, 0xffffffff), (0x00010000, 0x00010000), (0x0000ffff, 0x00010001),
    ]
    for op in ["l.add", "l.sub", "l.and", "l.or", "l.xor"]:
        for i, (a, b) in enumerate(arith_pairs):
            add_alu(op, f"{op} r3, r4, r5", 0xdeadbeef, a, b, (i & 1, (i >> 1) & 1, (i >> 2) & 1))
        for _ in range(8):
            add_alu(op, f"{op} r3, r4, r5", rand32(), rand32(), rand32(), rand_flags())

    # l.addc: test every edge pair with both CY_IN=0 and CY_IN=1
    for a, b in [
        (0, 0), (0xffffffff, 0), (0xffffffff, 1), (0x7fffffff, 0),
        (0x7fffffff, 1), (0x80000000, 0x7fffffff), (0x80000000, 0x80000000),
        (0xffffffff, 0xffffffff),
    ]:
        for cy_in in (0, 1):
            add_alu("l.addc", "l.addc r3, r4, r5", 0xdeadbeef, a, b, (cy_in ^ 1, cy_in, cy_in ^ 1))
    for _ in range(8):
        add_alu("l.addc", "l.addc r3, r4, r5", rand32(), rand32(), rand32(), rand_flags())

    # l.cmov: test both F=0 and F=1
    for a, b in [(0, 1), (0x12345678, 0x87654321), (0x80000000, 0x7fffffff), (0xffffffff, 0)]:
        for f_in in (0, 1):
            add_alu("l.cmov", "l.cmov r3, r4, r5", 0xdeadbeef, a, b, (f_in, f_in, f_in ^ 1))
    for _ in range(6):
        add_alu("l.cmov", "l.cmov r3, r4, r5", rand32(), rand32(), rand32(), rand_flags())

    # l.mul and l.mulu: hit overflow and non-overflow boundaries
    mul_pairs = [
        (0, 0), (0, 0xffffffff), (1, 0x7fffffff), (1, 0x80000000),
        (0xffffffff, 0xffffffff), (0xffffffff, 0x80000000), (0xffffffff, 0x80000001),
        (0x80000000, 0x80000000), (0x00010000, 0x00010000), (0x00008000, 0x0000ffff),
        (0x00008000, 0x00010000), (0xfffffffe, 0xfffffffd), (46340, 46340), (46341, 46341),
        (65535, 65537), (65536, 65536),
    ]
    for op in ["l.mul", "l.mulu"]:
        for i, (a, b) in enumerate(mul_pairs):
            add_alu(op, f"{op} r3, r4, r5", 0xdeadbeef, a, b, (i & 1, (i >> 1) & 1, (i >> 2) & 1))
        for _ in range(8):
            add_alu(op, f"{op} r3, r4, r5", rand32(), rand32(), rand32(), rand_flags())

    # l.div and l.divu: signs, truncation toward zero, divide-by-zero. INT_MIN / -1
    # is left out because QEMU 11.2 itself dies of an integer trap on it.
    div_pairs = [
        (0, 1), (0, 0xffffffff), (7, 2), (7, 0xfffffffe), (0xfffffff9, 2),
        (0xfffffff9, 0xfffffffe), (0x7fffffff, 1), (0x7fffffff, 0xffffffff),
        (0x80000000, 1), (0x80000000, 2), (0x80000000, 0xfffffffe),
        (0xffffffff, 2), (0xffffffff, 0xffffffff),
        (0, 0), (1, 0), (0x80000000, 0), (0xffffffff, 0),
    ]
    for op in ["l.div", "l.divu"]:
        for i, (a, b) in enumerate(div_pairs):
            add_alu(op, f"{op} r3, r4, r5", 0xdeadbeef, a, b, (i & 1, (i >> 1) & 1, (i >> 2) & 1))
        for _ in range(8):
            b = rand32() or 1
            add_alu(op, f"{op} r3, r4, r5", rand32(), rand32(), b, rand_flags())

    # --- Immediate ALU ---
    for op in ["l.addi", "l.xori", "l.muli"]:
        for a, imm in [
            (0, 0), (0, -1), (0, -32768), (0, 32767), (0x7fffffff, 1),
            (0x80000000, -1), (0xffffffff, 1), (0x00010000, -32768),
            (0x12345678, -1), (0x80000000, 1), (0x0000ffff, -32768), (0x5555aaaa, 0x5555),
        ]:
            add_alu(op, f"{op} r3, r4, {imm}", 0xdeadbeef, a, 0, rand_flags())
        for _ in range(6):
            imm = rng.randint(-32768, 32767)
            add_alu(op, f"{op} r3, r4, {imm}", rand32(), rand32(), 0, rand_flags())

    for a, imm in [
        (0, 0), (0xffffffff, 0), (0x7fffffff, 0), (0x80000000, -1),
        (0xffffffff, -1), (0x7fffffff, 1), (0x00000000, -1),
    ]:
        for cy_in in (0, 1):
            add_alu("l.addic", f"l.addic r3, r4, {imm}", 0xdeadbeef, a, 0, (0, cy_in, cy_in ^ 1))
    for _ in range(6):
        imm = rng.randint(-32768, 32767)
        add_alu("l.addic", f"l.addic r3, r4, {imm}", rand32(), rand32(), 0, rand_flags())

    for op in ALU_UIMM:
        for a, imm in [
            (0, 0), (0xffffffff, 0), (0xffffffff, 0x8000), (0xffffffff, 0xffff),
            (0x12345678, 0x8001), (0x80000000, 0xffff), (0x00000000, 0x8000),
        ]:
            add_alu(op, f"{op} r3, r4, {imm}", 0xdeadbeef, a, 0, rand_flags())
        for _ in range(6):
            imm = rng.randint(0, 65535)
            add_alu(op, f"{op} r3, r4, {imm}", rand32(), rand32(), 0, rand_flags())

    # l.movhi, l.adrp, l.nop
    for imm in [0, 1, 0x7fff, 0x8000, 0xffff, *(rng.randint(0, 65535) for _ in range(5))]:
        add_alu("l.movhi", f"l.movhi r3, {imm}", rand32(), 0, 0, rand_flags())
    for sym, _ in ADRP_SYMBOLS:
        add_alu("l.adrp", f"l.adrp r3, {sym}", rand32(), 0, 0, rand_flags())
    for imm in [0, 42, 0x1234]:
        add_alu("l.nop", f"l.nop {imm}", rand32(), rand32(), rand32(), rand_flags())

    # --- Shifts and rotates ---
    for op in SHIFT_RRR:
        for a, b in [
            (0x80000001, 0), (0x80000001, 1), (0x80000001, 15), (0x80000001, 31),
            (0x80000001, 32), (0x80000001, 33), (0x80000001, 63), (0x80000001, 0xffffffff),
            (0x7fffffff, 1), (0x7fffffff, 31), (0x12345678, 7), (0, 19),
        ]:
            add_alu(op, f"{op} r3, r4, r5", 0xdeadbeef, a, b, rand_flags())
        for _ in range(6):
            add_alu(op, f"{op} r3, r4, r5", rand32(), rand32(), rand32(), rand_flags())

    for op in SHIFT_IMM:
        for a, shamt in [
            (0x80000001, 0), (0x80000001, 1), (0x80000001, 15), (0x80000001, 31),
            (0x7fffffff, 1), (0x7fffffff, 31), (0x12345678, 7), (0xffffffff, 16),
        ]:
            add_alu(op, f"{op} r3, r4, {shamt}", 0xdeadbeef, a, 0, rand_flags())
        for _ in range(6):
            add_alu(op, f"{op} r3, r4, {rng.randrange(32)}", rand32(), rand32(), 0, rand_flags())

    # --- Extends and bit search ---
    ext_vals = [
        0x00000000, 0x00000001, 0x0000007f, 0x00000080, 0x000000ff,
        0x00007fff, 0x00008000, 0x0000ffff, 0x7fffffff, 0x80000000,
        0x80000001, 0x00010000, 0x12348080, 0xffffffff,
    ]
    for op in EXTEND_RR:
        for a in ext_vals:
            add_alu(op, f"{op} r3, r4", 0xdeadbeef, a, 0, rand_flags())
        for _ in range(6):
            add_alu(op, f"{op} r3, r4", rand32(), rand32(), 0, rand_flags())

    # --- Set-flag compares ---
    sf_pairs = [
        (0, 0), (0, 1), (1, 0), (0x7fffffff, 0x80000000), (0x80000000, 0x7fffffff),
        (0x80000000, 0x80000000), (0xffffffff, 0), (0, 0xffffffff),
        (0xffffffff, 0xffffffff), (0xfffffffe, 0xffffffff), (0x7fffffff, 0xffffffff),
    ]
    for op in SF_REG:
        for i, (a, b) in enumerate(sf_pairs):
            add_alu(op, f"{op} r4, r5", 0xdeadbeef, a, b, (i & 1, (i >> 1) & 1, (i >> 2) & 1))
        for _ in range(6):
            add_alu(op, f"{op} r4, r5", rand32(), rand32(), rand32(), rand_flags())

    # Include negative immediates for all l.sf*i including unsigned l.sf*ui!
    sf_imm_pairs = [
        (0, 0), (0, 1), (0, -1), (0, -32768), (0, 32767),
        (0x0000ffff, -1), (0x0000ffff, -32768), (0x7fffffff, 32767),
        (0x80000000, -1), (0x80000000, -32768), (0xffff8000, -32768),
        (0xfffffffe, -1), (0xffffffff, -1), (0xffffffff, 0),
    ]
    for op in SF_IMM:
        for i, (a, imm) in enumerate(sf_imm_pairs):
            add_alu(op, f"{op} r4, {imm}", 0xdeadbeef, a, 0, (i & 1, (i >> 1) & 1, (i >> 2) & 1))
        for _ in range(6):
            imm = rng.randint(-32768, 32767)
            add_alu(op, f"{op} r4, {imm}", rand32(), rand32(), 0, rand_flags())

    # --- Loads and stores (aligned offsets inside the 8-byte mem_slot) ---
    words = [(0x01827f80, 0xff00807f), (0xdeadbeef, 0x12345678)]
    for op, size in LOADS + STORES:
        asm = "{} r3, {}(r4)" if (op, size) in LOADS else "{} {}(r4), r5"
        offsets = range(0, 8, size)
        edges = [(o, i) for o in offsets for i in [-32768, -2048, -1, 0, 2047, 2048, 32767]]
        for i, (offset, imm) in enumerate(edges):
            add_memory(op, asm.format(op, imm), offset, imm, rand32(), rand32(), words[i % 2])
        for _ in range(4):
            offset, imm = rng.choice(offsets), rng.randint(-32768, 32767)
            add_memory(op, asm.format(op, imm), offset, imm, rand32(), rand32(),
                       (rand32(), rand32()))

    # --- Control transfers with delay slot ---
    for op in ["l.bf", "l.bnf"]:
        for backward in (False, True):
            for f_in in (0, 1):
                cases.append(Branch(op, backward, (f_in, f_in ^ 1, f_in)))
    for op in ["l.j", "l.jal", "l.jr", "l.jalr"]:
        for backward in (False, True):
            for f_in in (0, 1):
                cases.append(Branch(op, backward, (f_in, f_in, f_in ^ 1)))

    return cases


def generate_qemu(scratch, tools, rng):
    """Build one static OR1K ELF running all cases, execute under qemu-or1k, and record."""
    cases = build_qemu_cases(rng)
    buf_bytes = 32 * max(len(cases), 2)

    asm = [
        "# Stops each case. QEMU 11.2 aborts on l.trap in user mode.",
        ".set ILLEGAL, 0xfc000000",
        ".text",
        ".globl _start",
        "_text_start:",
        "",
        "# SIGILL handler: save test registers + SR + trap PC, advance PC by 4.",
        "# Linux/QEMU or1k ucontext_t: gpr[n] at 20+4*n, pc at 148, sr at 152.",
        "sigill_handler:",
        "    l.movhi r6, hi(out_ptr)",
        "    l.ori   r6, r6, lo(out_ptr)",
        "    l.lwz   r7, 0(r6)",
        "    l.lwz   r8, 32(r5)",    # r3
        "    l.sw    0(r7), r8",
        "    l.lwz   r8, 36(r5)",    # r4
        "    l.sw    4(r7), r8",
        "    l.lwz   r8, 40(r5)",    # r5
        "    l.sw    8(r7), r8",
        "    l.lwz   r8, 56(r5)",    # r9 (LR)
        "    l.sw    12(r7), r8",
        "    l.lwz   r8, 84(r5)",    # r16
        "    l.sw    16(r7), r8",
        "    l.lwz   r8, 88(r5)",    # r17
        "    l.sw    20(r7), r8",
        "    l.lwz   r8, 152(r5)",   # SR
        "    l.sw    24(r7), r8",
        "    l.lwz   r8, 148(r5)",   # PC of the illegal word
        "    l.sw    28(r7), r8",
        "    l.addi  r7, r7, 32",
        "    l.sw    0(r6), r7",
        "    l.addi  r8, r8, 4",
        "    l.sw    148(r5), r8",
        "    l.jr    r9",
        "    l.nop   0",
        "",
        "_start:",
        "    l.movhi r0, 0",
        "    l.movhi r3, hi(out_buf)",
        "    l.ori   r3, r3, lo(out_buf)",
        "    l.movhi r4, hi(out_ptr)",
        "    l.ori   r4, r4, lo(out_ptr)",
        "    l.sw    0(r4), r3",
        "",
        "    # rt_sigaction(SIGILL=4, &sigact, NULL, 8)",
        "    l.ori   r3, r0, 4",
        "    l.movhi r4, hi(sigact)",
        "    l.ori   r4, r4, lo(sigact)",
        "    l.ori   r5, r0, 0",
        "    l.ori   r6, r0, 8",
        "    l.ori   r11, r0, 134",
        "    l.sys   1",
        "    l.nop   0",
        "    l.sfeqi r11, 0",
        "    l.bf    selftest_1",
        "    l.nop   0",
        "    l.ori   r3, r0, 98",
        "    l.ori   r11, r0, 94",
        "    l.sys   1",
        "    l.nop   0",
        "",
        "selftest_1:",
        "    l.sfeq  r0, r0",
        "    l.movhi r20, 0x8000",
        "    l.add   r20, r20, r20",
        "    .word ILLEGAL",
        "    l.movhi r6, hi(out_buf)",
        "    l.ori   r6, r6, lo(out_buf)",
        "    l.lwz   r7, 24(r6)",
        "    l.andi  r7, r7, 0x0e00",
        "    l.sfeqi r7, 0x0e00",
        "    l.bf    selftest_2",
        "    l.nop   0",
        "    l.ori   r3, r0, 99",
        "    l.ori   r11, r0, 94",
        "    l.sys   1",
        "    l.nop   0",
        "",
        "selftest_2:",
        "    l.sfne  r0, r0",
        "    l.add   r20, r0, r0",
        "    .word ILLEGAL",
        "    l.movhi r6, hi(out_buf)",
        "    l.ori   r6, r6, lo(out_buf)",
        "    l.lwz   r7, 56(r6)",
        "    l.andi  r7, r7, 0x0e00",
        "    l.sfeqi r7, 0",
        "    l.bf    selftest_ok",
        "    l.nop   0",
        "    l.ori   r3, r0, 99",
        "    l.ori   r11, r0, 94",
        "    l.sys   1",
        "    l.nop   0",
        "",
        "selftest_ok:",
        "    l.movhi r3, hi(out_buf)",
        "    l.ori   r3, r3, lo(out_buf)",
        "    l.movhi r4, hi(out_ptr)",
        "    l.ori   r4, r4, lo(out_ptr)",
        "    l.sw    0(r4), r3",
        "    l.movhi r18, hi(mem_slot)",
        "    l.ori   r18, r18, lo(mem_slot)",
    ]

    for i, case in enumerate(cases):
        if isinstance(case, Operation):
            asm += [
                *(f"    {line}" for line in case.setup()),
                f"tc_{i}:",
                f"    {case.asm}",
                "    l.lwz   r16, 0(r18)",
                "    l.lwz   r17, 4(r18)",
                f"tc_{i}_trap:",
                "    .word ILLEGAL",
            ]
        else:
            op = case.name
            # For link instructions, copy r9 in the delay slot to verify the slot
            # observes the updated link register (manual section 5.3 pp. 66-67).
            slot = "l.ori   r16, r9, 0" if op in ("l.jal", "l.jalr") else "l.ori   r16, r0, 0x55"
            jump = f"{op} r5" if op in ("l.jr", "l.jalr") else f"{op} tc_{i}_taken"
            setup = [
                *(f"    {s}" for s in emit_load_u32("r9", LR_IN)),
                f"    l.movhi r5, hi(tc_{i}_taken)",
                f"    l.ori   r5, r5, lo(tc_{i}_taken)",
                "    l.ori   r16, r0, 0",
                "    l.ori   r17, r0, 0",
                *(f"    {s}" for s in emit_set_flags(*case.flags)),
            ]
            if case.backward:
                asm += [
                    f"    l.j     tc_{i}_setup",
                    "    l.nop   0",
                    f"tc_{i}_taken:",
                    "    l.ori   r17, r0, 2",
                    f"    l.j     tc_{i}_trap",
                    "    l.nop   0",
                    f"tc_{i}_setup:",
                    *setup,
                    f"tc_{i}:",
                    f"    {jump}",
                    f"    {slot}",
                    "    l.ori   r17, r0, 1",
                    f"tc_{i}_trap:",
                    "    .word ILLEGAL",
                ]
            else:
                asm += [
                    *setup,
                    f"tc_{i}:",
                    f"    {jump}",
                    f"    {slot}",
                    "    l.ori   r17, r0, 1",
                    f"    l.j     tc_{i}_trap",
                    "    l.nop   0",
                    f"tc_{i}_taken:",
                    "    l.ori   r17, r0, 2",
                    f"tc_{i}_trap:",
                    "    .word ILLEGAL",
                ]

    asm += [
        "    # Write out_buf to stdout in a loop until all bytes are written.",
        "    l.movhi r4, hi(out_buf)",
        "    l.ori   r4, r4, lo(out_buf)",
        "    l.movhi r6, hi(out_ptr)",
        "    l.ori   r6, r6, lo(out_ptr)",
        "    l.lwz   r5, 0(r6)",
        "    l.sub   r5, r5, r4",
        "write_loop:",
        "    l.sfeqi r5, 0",
        "    l.bf    write_done",
        "    l.nop   0",
        "    l.ori   r3, r0, 1",
        "    l.ori   r11, r0, 64",
        "    l.sys   1",
        "    l.nop   0",
        "    l.sflesi r11, 0",
        "    l.bf    write_err",
        "    l.nop   0",
        "    l.add   r4, r4, r11",
        "    l.sub   r5, r5, r11",
        "    l.j     write_loop",
        "    l.nop   0",
        "write_err:",
        "    l.ori   r3, r0, 97",
        "    l.ori   r11, r0, 94",
        "    l.sys   1",
        "    l.nop   0",
        "write_done:",
        "    l.ori   r3, r0, 0",
        "    l.ori   r11, r0, 94",
        "    l.sys   1",
        "    l.nop   0",
        "",
        ".data",
        ".balign 4",
        "sigact:",
        "    .long sigill_handler",
        "    .long 4",       # SA_SIGINFO
        "    .long 0",       # sa_restorer
        "    .long 0",       # sa_mask[0]
        "    .long 0",       # sa_mask[1]
        "out_ptr:",
        "    .long 0",
        ".balign 8",
        "mem_slot:",
        "    .long 0",
        "    .long 0",
        "",
        ".bss",
        ".balign 4",
        "out_buf:",
        f"    .space {buf_bytes}",
    ]

    elf, text_bytes, symbols = assemble_and_link("\n".join(asm) + "\n", scratch, tools, "qemu")
    stdout = run(tools["qemu"], elf, binary=True)
    expected_len = 32 * len(cases)
    if len(stdout) != expected_len:
        raise RuntimeError(f"qemu-or1k produced {len(stdout)} bytes, expected {expected_len}")

    text_start = symbols["_text_start"]
    mem_addr = symbols["mem_slot"]
    records = []

    for i, case in enumerate(cases):
        r3, r4, r5, r9, r16, r17, sr, trap_pc = struct.unpack(">8I", stdout[32 * i:32 * (i + 1)])
        want_trap_pc = symbols[f"tc_{i}_trap"]
        if trap_pc != want_trap_pc:
            raise RuntimeError(
                f"case {i} ({case.name}): trap PC {trap_pc:#x} != expected {want_trap_pc:#x}"
            )
        pc = symbols[f"tc_{i}"]
        word = word_at(text_bytes, text_start, pc)
        f_out, cy_out, ov_out = sr_flags(sr)
        fl_out = flags_str(f_out, cy_out, ov_out)
        flags_in = flags_str(*case.flags)
        if isinstance(case, Operation):
            r4_in = case.r4 + mem_addr if case.memory else case.r4
            m0, m1 = case.memory or (0, 0)
            records.append(
                f"op {case.name} {word:08x} {pc:08x} | "
                f"{case.r3:08x} {r4_in & 0xffffffff:08x} {case.r5:08x} {flags_in} "
                f"{mem_addr:08x} {m0:08x} {m1:08x} | "
                f"{r3:08x} {r4:08x} {r5:08x} {fl_out} {r16:08x} {r17:08x}"
            )
        else:
            slot_word = word_at(text_bytes, text_start, pc + 4)
            taken_pc = symbols[f"tc_{i}_taken"]
            if r17 not in (1, 2):
                raise RuntimeError(f"branch case {i} ({case.name}): unexpected marker r17={r17:#x}")
            next_pc = pc + 8 if r17 == 1 else taken_pc
            records.append(
                f"branch {case.name} {word:08x} {slot_word:08x} {pc:08x} | "
                f"{taken_pc:08x} {LR_IN:08x} {flags_in} | "
                f"{next_pc:08x} {r9:08x} {r16:08x} {fl_out}"
            )

    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mode",
        choices=["all", "encodings", "qemu"],
        default="all",
        help="which fixture files to record (default: all)",
    )
    parser.add_argument(
        "output_dir",
        nargs="?",
        default=str(REPO_ROOT / "crates/isa-or1k/tests/data"),
        help="directory for recorded fixture files",
    )
    parser.add_argument("--as", dest="as_bin", default="or1k-elf-as")
    parser.add_argument("--ld", dest="ld_bin", default="or1k-elf-ld")
    parser.add_argument("--objcopy", dest="objcopy_bin", default="or1k-elf-objcopy")
    parser.add_argument("--nm", dest="nm_bin", default="or1k-elf-nm")
    parser.add_argument("--qemu", dest="qemu_bin", default="qemu-or1k")
    args = parser.parse_args()

    tools = {
        "as": args.as_bin,
        "ld": args.ld_bin,
        "objcopy": args.objcopy_bin,
        "nm": args.nm_bin,
        "qemu": args.qemu_bin,
    }
    out = pathlib.Path(args.output_dir)

    with tempfile.TemporaryDirectory() as tmp:
        scratch = pathlib.Path(tmp)
        if args.mode in ("all", "encodings"):
            rng = random.Random(1000)
            as_ver = tool_version(tools["as"])
            records = generate_encodings(scratch, tools, rng)
            count = write_records(
                out / "encodings.txt",
                f"{as_ver}. Written by scripts/or1k-fixtures.py.",
                records,
            )
            print("encodings", count, "records")

        if args.mode in ("all", "qemu"):
            rng = random.Random(2000)
            as_ver = tool_version(tools["as"])
            qemu_ver = tool_version(tools["qemu"])
            records = generate_qemu(scratch, tools, rng)
            count = write_records(
                out / "qemu.txt",
                f"{as_ver}; {qemu_ver}. Written by scripts/or1k-fixtures.py.",
                records,
            )
            print("qemu", count, "records")


if __name__ == "__main__":
    main()
