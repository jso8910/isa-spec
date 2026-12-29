//! ORBIS32 integer instruction effects and encodings.
//!
//! Reference: OpenRISC 1000 Architecture Manual, version 1.4 rev 0 (February 20,
//! 2022). Conventions:
//!
//! - General-purpose registers `r0`..`r31` have 5-bit identifiers. In
//!   architecture version 1.4 (section 4.4), `r0` is kept zero by software
//!   convention rather than hard-wired to zero, so it is modelled as an
//!   ordinary read/write GPR.
//! - The PC (`REG_PC`, identifier 32) and the integer status bits of `SR`
//!   (`REG_F` = `SR[F]`, `REG_CY` = `SR[CY]`, `REG_OV` = `SR[OV]`, identifiers
//!   33..=35) use 6-bit identifiers outside the GPR space.
//! - PC reads yield the instruction's own address (`pc_read_offset = 0`).
//!   Branches and jumps have one delay slot (section 5.3, `CPUCFGR[ND] = 0`),
//!   so `l.jal` and `l.jalr` store `PC + 8` into `r9` (`LR`).
//! - Reserved encoding bits are fixed to 0, matching GNU `or1k-elf-as`.
//! - Optional range exceptions (`SR[OVE]` / `AECR`) and privilege/MMU
//!   exceptions are not modelled; flag updates always occur.

use isa_spec::instruction_semantics::{
    Effect, Expr, Register, add, add_carry_out, add_overflow, and_expr, arithmetic_shift_right,
    bool_const, concat, constant, derived_value, equal, extract, fixed_register, immediate_field,
    logical_shift_right, mul, not_expr, or_expr, read_fixed_register, read_memory,
    read_register_field, register_field, riscv_signed_divide, rotate_right, select, shift_left,
    sign_extend, signed_less_than, sub, sub_overflow, unsigned_divide, unsigned_less_than,
    xor_expr, zero_extend,
};
pub use isa_spec::isa_specification::decode_word;
use isa_spec::isa_specification::{
    ArchitecturalRegister, ISA, Instruction, InstructionField, InstructionForm, StackDirection,
    StackPointer, c, dv, field_in,
};

/// GPR identifiers are the 5-bit register fields of the encoding.
const GPR_IDENTIFIER_WIDTH: u16 = 5;
/// Special registers (`PC` and `SR` flag bits) lie outside the GPR space.
const SPECIAL_IDENTIFIER_WIDTH: u16 = 6;

/// ABI stack pointer `r1`.
pub const REG_SP: Register = Register(1);
/// ABI frame pointer `r2`.
pub const REG_FP: Register = Register(2);
/// Link register `r9` written by `l.jal` and `l.jalr` (sections 4.4, 5.3).
pub const REG_LR: Register = Register(9);
/// Program counter (separate from GPRs).
pub const REG_PC: Register = Register(32);
/// Conditional branch flag `SR[F]` (section 4.6, bit 9).
pub const REG_F: Register = Register(33);
/// Carry flag `SR[CY]` (section 4.6, bit 10).
pub const REG_CY: Register = Register(34);
/// Overflow flag `SR[OV]` (section 4.6, bit 11).
pub const REG_OV: Register = Register(35);

/// Disjoint 5-bit patterns matching every register except `r9` (`LR`).
const NON_LR_PATTERNS: [&str; 5] = ["1xxxx", "00xxx", "011xx", "0101x", "01000"];

const OPCODE_J: &str = "000000";
const OPCODE_JAL: &str = "000001";
const OPCODE_ADRP: &str = "000010";
const OPCODE_BNF: &str = "000011";
const OPCODE_BF: &str = "000100";
const OPCODE_NOP_8: &str = "00010101"; // 0x15 in bits 31:24
const OPCODE_MOVHI: &str = "000110";
const OPCODE_JR: &str = "010001";
const OPCODE_JALR: &str = "010010";
const OPCODE_LWZ: &str = "100001";
const OPCODE_LWS: &str = "100010";
const OPCODE_LBZ: &str = "100011";
const OPCODE_LBS: &str = "100100";
const OPCODE_LHZ: &str = "100101";
const OPCODE_LHS: &str = "100110";
const OPCODE_ADDI: &str = "100111";
const OPCODE_ADDIC: &str = "101000";
const OPCODE_ANDI: &str = "101001";
const OPCODE_ORI: &str = "101010";
const OPCODE_XORI: &str = "101011";
const OPCODE_MULI: &str = "101100";
const OPCODE_SHIFT_IMM: &str = "101110";
const OPCODE_SF_IMM: &str = "101111";
const OPCODE_SW: &str = "110101";
const OPCODE_SB: &str = "110110";
const OPCODE_SH: &str = "110111";
const OPCODE_ALU: &str = "111000";
const OPCODE_SF: &str = "111001";

/// ORBIS32 instructions omitted from [`isa`], each with the reason.
///
/// ORBIS64-only instructions (`l.ld`, `l.sd`) are outside ORBIS32 and not
/// listed here.
pub fn unsupported_by_spec() -> &'static [(&'static str, &'static str)] {
    &[
        (
            "l.sys",
            "raises a system call exception into supervisor mode",
        ),
        ("l.trap", "raises a trap/debug exception"),
        (
            "l.rfe",
            "restores PC and SR from supervisor SPRs EPCR and ESR",
        ),
        ("l.mfspr", "reads an arbitrary SPR selected at runtime"),
        ("l.mtspr", "writes an arbitrary SPR selected at runtime"),
        (
            "l.msync",
            "memory ordering barrier with no single-core state effect",
        ),
        (
            "l.psync",
            "pipeline flush with no architectural state effect",
        ),
        (
            "l.csync",
            "context/MMU synchronization with no base state effect",
        ),
        ("l.lwa", "places a physical-address atomic reservation"),
        ("l.swa", "stores conditionally on an atomic reservation"),
        ("l.mac", "uses optional MAC-unit SPRs MACHI/MACLO (group 5)"),
        (
            "l.maci",
            "uses optional MAC-unit SPRs MACHI/MACLO (group 5)",
        ),
        (
            "l.macu",
            "uses optional MAC-unit SPRs MACHI/MACLO (group 5)",
        ),
        ("l.msb", "uses optional MAC-unit SPRs MACHI/MACLO (group 5)"),
        (
            "l.msbu",
            "uses optional MAC-unit SPRs MACHI/MACLO (group 5)",
        ),
        (
            "l.macrc",
            "reads and clears optional MAC-unit SPRs MACHI/MACLO",
        ),
        (
            "l.muld",
            "writes optional MAC-unit SPRs MACHI/MACLO (group 5)",
        ),
        (
            "l.muldu",
            "writes optional MAC-unit SPRs MACHI/MACLO (group 5)",
        ),
        ("l.lf", "floating-point NaN-boxing load for ORFPX"),
        (
            "l.cust1",
            "reserved for implementation-defined custom instructions",
        ),
        (
            "l.cust2",
            "reserved for implementation-defined custom instructions",
        ),
        (
            "l.cust3",
            "reserved for implementation-defined custom instructions",
        ),
        (
            "l.cust4",
            "reserved for implementation-defined custom instructions",
        ),
        (
            "l.cust5",
            "reserved for implementation-defined custom instructions",
        ),
        (
            "l.cust6",
            "reserved for implementation-defined custom instructions",
        ),
        (
            "l.cust7",
            "reserved for implementation-defined custom instructions",
        ),
        (
            "l.cust8",
            "reserved for implementation-defined custom instructions",
        ),
    ]
}

fn c32(value: u32) -> Expr {
    constant(value.into(), 32)
}

fn derived(name: &str) -> Expr {
    derived_value(name)
}

// Fields, most significant first in each form.

fn rd() -> InstructionField {
    InstructionField::variable("rd", 5)
        .merge_mode_uses()
        .register_write()
}

fn ra() -> InstructionField {
    InstructionField::variable("ra", 5)
        .merge_mode_uses()
        .register_read()
}

fn rb() -> InstructionField {
    InstructionField::variable("rb", 5)
        .merge_mode_uses()
        .register_read()
}

fn imm(name: &str, width: usize) -> InstructionField {
    InstructionField::variable(name, width).immediate()
}

fn read_gpr(field: &str) -> Expr {
    read_register_field(field, 32)
}

fn write_rd(value: Expr) -> Effect {
    Effect::write_register(register_field("rd"), value)
}

fn read_flag(flag: Register) -> Expr {
    read_fixed_register(flag, SPECIAL_IDENTIFIER_WIDTH, 1)
}

fn write_flag(flag: Register, value: Expr) -> Effect {
    Effect::write_register(fixed_register(flag, SPECIAL_IDENTIFIER_WIDTH), value)
}

fn pc() -> Expr {
    read_fixed_register(REG_PC, SPECIAL_IDENTIFIER_WIDTH, 32)
}

fn write_pc_if(guard: Expr, value: Expr) -> Effect {
    Effect::write_register_if(
        guard,
        fixed_register(REG_PC, SPECIAL_IDENTIFIER_WIDTH),
        value,
    )
}

fn write_lr(value: Expr) -> Effect {
    Effect::write_register(fixed_register(REG_LR, GPR_IDENTIFIER_WIDTH), value)
}

fn instruction(name: &str, form: InstructionForm, effects: Vec<Effect>) -> Instruction {
    Instruction::new(name, 32).form(form).effects(effects)
}

fn sext16(name: &str) -> Expr {
    sign_extend(immediate_field(name), 32)
}

fn zext16(name: &str) -> Expr {
    zero_extend(immediate_field(name), 32)
}

/// Low five bits of `value` as a 32-bit shift/rotate amount (section 5.3:
/// bit 5 is ignored in 32-bit implementations).
fn shift_amount(value: Expr) -> Expr {
    zero_extend(extract(value, 4, 0), 32)
}

/// 3-register ALU instruction under opcode `0x38` with 2-bit `op9_8` and 4-bit `op3_0`.
fn alu_rrr(
    name: &str,
    op9_8: &'static str,
    op3_0: &'static str,
    effects: Vec<Effect>,
) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([
            c(OPCODE_ALU),
            rd(),
            ra(),
            rb(),
            c("0"),
            c(op9_8),
            c("0000"),
            c(op3_0),
        ])
        .derived_value(dv("a", read_gpr("ra")))
        .derived_value(dv("b", read_gpr("rb")));
    instruction(name, form, effects)
}

/// 3-register shift/rotate instruction under opcode `0x38` (bits 9:6 = `op9_6`, 3:0 = `1000`).
fn shift_rrr(name: &str, op9_6: &'static str, value: Expr) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([
            c(OPCODE_ALU),
            rd(),
            ra(),
            rb(),
            c("0"),
            c(op9_6),
            c("00"),
            c("1000"),
        ])
        .derived_value(dv("a", read_gpr("ra")))
        .derived_value(dv("shamt", shift_amount(read_gpr("rb"))));
    instruction(name, form, vec![write_rd(value)])
}

/// Shift/rotate by 6-bit immediate `L` under opcode `0x2e` (bit 5 ignored on 32-bit).
fn shift_imm(name: &str, op7_6: &'static str, value: Expr) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([
            c(OPCODE_SHIFT_IMM),
            rd(),
            ra(),
            c("00000000"),
            c(op7_6),
            imm("shamt", 6),
        ])
        .derived_value(dv("a", read_gpr("ra")))
        .derived_value(dv("shamt", shift_amount(immediate_field("shamt"))));
    instruction(name, form, vec![write_rd(value)])
}

/// Register-immediate ALU instruction (`opcode | D | A | imm16`).
fn alu_imm(
    name: &str,
    opcode: &'static str,
    signed_imm: bool,
    effects: Vec<Effect>,
) -> Instruction {
    let imm_val = if signed_imm {
        sext16("imm")
    } else {
        zext16("imm")
    };
    let form = InstructionForm::new("base")
        .fields([c(opcode), rd(), ra(), imm("imm", 16)])
        .derived_value(dv("a", read_gpr("ra")))
        .derived_value(dv("b", imm_val));
    instruction(name, form, effects)
}

/// Sign/zero extend instruction under opcode `0x38` (bits 15:10 reserved, 9:6 = `op9_6`, 3:0 = `op3_0`).
fn extend_rr(name: &str, op9_6: &'static str, op3_0: &'static str, value: Expr) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([
            c(OPCODE_ALU),
            rd(),
            ra(),
            c("000000"),
            c(op9_6),
            c("00"),
            c(op3_0),
        ])
        .derived_value(dv("a", read_gpr("ra")));
    instruction(name, form, vec![write_rd(value)])
}

/// `l.ff1` (`op9_8 = "00"`) or `l.fl1` (`op9_8 = "01"`), section 5.3 pp. 63-64.
fn find_bit(name: &str, op9_8: &'static str, first_from_lsb: bool) -> Instruction {
    let a = derived("a");
    let result = if first_from_lsb {
        (0..32u16).rev().fold(c32(0), |acc, bit| {
            select(extract(a.clone(), bit, bit), c32(u32::from(bit) + 1), acc)
        })
    } else {
        (0..32u16).fold(c32(0), |acc, bit| {
            select(extract(a.clone(), bit, bit), c32(u32::from(bit) + 1), acc)
        })
    };
    let form = InstructionForm::new("base")
        .fields([
            c(OPCODE_ALU),
            rd(),
            ra(),
            c("000000"),
            c(op9_8),
            c("0000"),
            c("1111"),
        ])
        .derived_value(dv("a", read_gpr("ra")));
    instruction(name, form, vec![write_rd(result)])
}

/// Effects for `l.add` and `l.addi` (with `with_carry = false`) or `l.addc` and
/// `l.addic` (`with_carry = true`). Updates `SR[CY]` and `SR[OV]`.
fn add_effects(with_carry: bool) -> Vec<Effect> {
    let (a, b) = (derived("a"), derived("b"));
    let carry_in = if with_carry {
        read_flag(REG_CY)
    } else {
        bool_const(false)
    };
    let sum = if with_carry {
        add(add(a.clone(), b.clone()), zero_extend(carry_in.clone(), 32))
    } else {
        add(a.clone(), b.clone())
    };
    vec![
        write_rd(sum),
        write_flag(
            REG_CY,
            add_carry_out(a.clone(), b.clone(), carry_in.clone(), 32),
        ),
        write_flag(REG_OV, add_overflow(a, b, carry_in, 32)),
    ]
}

/// Effects for `l.mul` and `l.muli`: low 32 bits of signed product, `SR[OV]`
/// set on signed overflow, `SR[CY]` unchanged (section 5.3 pp. 88, 91).
fn signed_mul_effects() -> Vec<Effect> {
    let (a, b) = (derived("a"), derived("b"));
    let wide = mul(sign_extend(a.clone(), 64), sign_extend(b.clone(), 64));
    let low = extract(wide.clone(), 31, 0);
    let overflow = not_expr(equal(sign_extend(low.clone(), 64), wide));
    vec![write_rd(low), write_flag(REG_OV, overflow)]
}

/// Effects for `l.mulu`: low 32 bits of unsigned product, `SR[CY]` set on
/// unsigned overflow, `SR[OV]` unchanged (section 5.3 p. 92).
fn unsigned_mul_effects() -> Vec<Effect> {
    let (a, b) = (derived("a"), derived("b"));
    let wide = mul(zero_extend(a, 64), zero_extend(b, 64));
    let overflow = not_expr(equal(extract(wide.clone(), 63, 32), c32(0)));
    vec![write_rd(extract(wide, 31, 0)), write_flag(REG_CY, overflow)]
}

const DIVIDES_BY_ZERO: &str = "the divisor in rB is 0";

fn divides_by_zero() -> Expr {
    equal(derived("b"), c32(0))
}

/// The signed quotient of `i32::MIN / -1` has no representation.
fn quotient_overflows() -> Expr {
    and_expr(
        equal(derived("a"), c32(0x8000_0000)),
        equal(derived("b"), c32(u32::MAX)),
    )
}

/// Effects for `l.div` (section 5.3 p. 55).
///
/// The manual leaves `rD` undefined on division by zero, and says nothing about
/// `i32::MIN / -1`. This uses the results of RISC-V division, and sets `SR[OV]`
/// in both cases. QEMU agrees on the flag for division by zero. It crashes on
/// `i32::MIN / -1`, so nothing confirms that case. Both cases are marked with
/// `undefined_if`.
fn signed_div_effects() -> Vec<Effect> {
    let (a, b) = (derived("a"), derived("b"));
    vec![
        write_rd(riscv_signed_divide(a, b, 32)),
        write_flag(REG_OV, or_expr(divides_by_zero(), quotient_overflows())),
    ]
}

/// Effects for `l.divu` (section 5.3 p. 56, section 16.14 p. 348).
///
/// The prose on p. 56 says "overflow flag" (an editorial typo), while both the
/// pseudocode on p. 56 and `AECR[DBZE]` on p. 348 specify `SR[CY]`. On divide
/// by zero `rD` is architecturally undefined; `unsigned_divide` yields
/// `u32::MAX` (SMT-LIB `bvudiv`), and `undefined_if` marks the case.
fn unsigned_div_effects() -> Vec<Effect> {
    let (a, b) = (derived("a"), derived("b"));
    vec![
        write_rd(unsigned_divide(a, b)),
        write_flag(REG_CY, divides_by_zero()),
    ]
}

/// `l.movhi rD, K` (section 5.3 p. 83): `K << 16`. Bit 16 is 0 (bit 16 = 1 is `l.macrc`).
fn movhi() -> Instruction {
    let form = InstructionForm::new("base").fields([
        c(OPCODE_MOVHI),
        rd(),
        c("0000"),
        c("0"),
        imm("imm", 16),
    ]);
    instruction(
        "l.movhi",
        form,
        vec![write_rd(concat([immediate_field("imm"), constant(0, 16)]))],
    )
}

/// `l.adrp rD, I` (section 5.3 p. 40): `(PC & -8192) + (I[18:0] << 13)`.
fn adrp() -> Instruction {
    let form = InstructionForm::new("base").fields([c(OPCODE_ADRP), rd(), imm("imm", 21)]);
    let page = and_expr(pc(), c32(!0x1fff));
    let offset = concat([extract(immediate_field("imm"), 18, 0), constant(0, 13)]);
    instruction("l.adrp", form, vec![write_rd(add(page, offset))])
}

/// `l.nop K` (section 5.3 p. 93): no architectural state effects. The assembly
/// syntax marks every K but 0, which can have a meaning in a simulator.
fn nop() -> Instruction {
    let form =
        InstructionForm::new("base").fields([c(OPCODE_NOP_8), c("00000000"), imm("imm", 16)]);
    instruction("l.nop", form, vec![])
}

/// Register and immediate set-flag instructions (`l.sf*` and `l.sf*i`).
///
/// Section 5.3 pp. 102-121: all `l.sf*i` forms sign-extend the 16-bit
/// immediate, including the unsigned comparisons `l.sf*ui`.
fn set_flags() -> Vec<Instruction> {
    let (a, b) = (|| derived("a"), || derived("b"));
    let comparisons: [(&str, &'static str, Expr); 10] = [
        ("eq", "00000", equal(a(), b())),
        ("ne", "00001", not_expr(equal(a(), b()))),
        ("gtu", "00010", unsigned_less_than(b(), a())),
        ("geu", "00011", not_expr(unsigned_less_than(a(), b()))),
        ("ltu", "00100", unsigned_less_than(a(), b())),
        ("leu", "00101", not_expr(unsigned_less_than(b(), a()))),
        ("gts", "01010", signed_less_than(b(), a())),
        ("ges", "01011", not_expr(signed_less_than(a(), b()))),
        ("lts", "01100", signed_less_than(a(), b())),
        ("les", "01101", not_expr(signed_less_than(b(), a()))),
    ];
    let mut out = Vec::with_capacity(20);
    for (suffix, cond, expr) in comparisons {
        let reg_form = InstructionForm::new("base")
            .fields([c(OPCODE_SF), c(cond), ra(), rb(), c("00000000000")])
            .derived_value(dv("a", read_gpr("ra")))
            .derived_value(dv("b", read_gpr("rb")));
        out.push(instruction(
            &format!("l.sf{suffix}"),
            reg_form,
            vec![write_flag(REG_F, expr.clone())],
        ));
        let imm_form = InstructionForm::new("base")
            .fields([c(OPCODE_SF_IMM), c(cond), ra(), imm("imm", 16)])
            .derived_value(dv("a", read_gpr("ra")))
            .derived_value(dv("b", sext16("imm")));
        out.push(instruction(
            &format!("l.sf{suffix}i"),
            imm_form,
            vec![write_flag(REG_F, expr)],
        ));
    }
    out
}

/// PC-relative branch or jump (`l.j`, `l.jal`, `l.bnf`, `l.bf`).
///
/// The 26-bit immediate is shifted left 2, sign-extended to 32 bits, and added
/// to the branch/jump instruction's own address (section 5.3 pp. 43-44, 65-66).
/// With one delay slot, `l.jal` writes `PC + 8` into `r9`.
fn pc_rel_jump(name: &str, opcode: &'static str, guard: Expr, link: bool) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([c(opcode), imm("imm", 26)])
        .derived_value(dv(
            "target",
            add(
                pc(),
                sign_extend(concat([immediate_field("imm"), constant(0, 2)]), 32),
            ),
        ));
    let mut effects = Vec::new();
    if link {
        effects.push(write_lr(add(pc(), c32(8))));
    }
    effects.push(write_pc_if(guard, derived("target")));
    instruction(name, form, effects)
}

/// Register-indirect jump (`l.jr`, `l.jalr`, section 5.3 pp. 67-68).
///
/// Section 5.3 p. 67 forbids `rB == r9` on `l.jalr` because an exception in the
/// delay slot may re-execute the instruction.
fn reg_jump(name: &str, opcode: &'static str, link: bool) -> Instruction {
    let mut form =
        InstructionForm::new("base").fields([c(opcode), c("0000000000"), rb(), c("00000000000")]);
    let mut effects = Vec::new();
    if link {
        form = form.when(field_in("rb", NON_LR_PATTERNS));
        effects.push(write_lr(add(pc(), c32(8))));
    }
    effects.push(write_pc_if(bool_const(true), read_gpr("rb")));
    instruction(name, form, effects)
}

/// Load of `width` bits from `rA + exts(imm16)`, extended to 32 bits.
fn load(name: &str, opcode: &'static str, width: u16, signed: bool) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([c(opcode), rd(), ra(), imm("imm", 16)])
        .derived_value(dv("address", add(read_gpr("ra"), sext16("imm"))));
    let raw = read_memory(derived("address"), width);
    let value = if width == 32 {
        raw
    } else if signed {
        sign_extend(raw, 32)
    } else {
        zero_extend(raw, 32)
    };
    instruction(name, form, vec![write_rd(value)])
}

/// Store of the low `width` bits of `rB` to `rA + exts(imm_15_11 || imm_10_0)`.
///
/// Section 5.3 pp. 100, 122, 130: the 16-bit displacement is split across
/// bits 25:21 (high 5 bits) and bits 10:0 (low 11 bits).
fn store(name: &str, opcode: &'static str, width: u16) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([
            c(opcode),
            imm("imm_15_11", 5),
            ra(),
            rb(),
            imm("imm_10_0", 11),
        ])
        .derived_value(dv(
            "address",
            add(
                read_gpr("ra"),
                sign_extend(
                    concat([immediate_field("imm_15_11"), immediate_field("imm_10_0")]),
                    32,
                ),
            ),
        ));
    let value = if width == 32 {
        read_gpr("rb")
    } else {
        extract(read_gpr("rb"), width - 1, 0)
    };
    instruction(
        name,
        form,
        vec![Effect::write_memory(derived("address"), value, width)],
    )
}

/// Every supported ORBIS32 Class I and II integer instruction.
pub fn instructions() -> Vec<Instruction> {
    let (a, b, sh) = (|| derived("a"), || derived("b"), || derived("shamt"));
    let mut all = vec![
        // Control flow
        pc_rel_jump("l.j", OPCODE_J, bool_const(true), false),
        pc_rel_jump("l.jal", OPCODE_JAL, bool_const(true), true),
        adrp(),
        pc_rel_jump("l.bnf", OPCODE_BNF, not_expr(read_flag(REG_F)), false),
        pc_rel_jump("l.bf", OPCODE_BF, read_flag(REG_F), false),
        nop(),
        movhi(),
        reg_jump("l.jr", OPCODE_JR, false),
        reg_jump("l.jalr", OPCODE_JALR, true),
        // Loads
        load("l.lwz", OPCODE_LWZ, 32, false),
        load("l.lws", OPCODE_LWS, 32, true),
        load("l.lbz", OPCODE_LBZ, 8, false),
        load("l.lbs", OPCODE_LBS, 8, true),
        load("l.lhz", OPCODE_LHZ, 16, false),
        load("l.lhs", OPCODE_LHS, 16, true),
        // Immediate ALU (l.andi and l.ori zero-extend; l.addi, l.addic, l.xori, l.muli sign-extend)
        alu_imm("l.addi", OPCODE_ADDI, true, add_effects(false)),
        alu_imm("l.addic", OPCODE_ADDIC, true, add_effects(true)),
        alu_imm(
            "l.andi",
            OPCODE_ANDI,
            false,
            vec![write_rd(and_expr(a(), b()))],
        ),
        alu_imm(
            "l.ori",
            OPCODE_ORI,
            false,
            vec![write_rd(or_expr(a(), b()))],
        ),
        alu_imm(
            "l.xori",
            OPCODE_XORI,
            true,
            vec![write_rd(xor_expr(a(), b()))],
        ),
        alu_imm("l.muli", OPCODE_MULI, true, signed_mul_effects()),
        // Immediate shifts and rotate
        shift_imm("l.slli", "00", shift_left(a(), sh())),
        shift_imm("l.srli", "01", logical_shift_right(a(), sh())),
        shift_imm("l.srai", "10", arithmetic_shift_right(a(), sh())),
        shift_imm("l.rori", "11", rotate_right(a(), sh())),
        // Stores
        store("l.sw", OPCODE_SW, 32),
        store("l.sb", OPCODE_SB, 8),
        store("l.sh", OPCODE_SH, 16),
        // Register-register ALU
        alu_rrr("l.add", "00", "0000", add_effects(false)),
        alu_rrr("l.addc", "00", "0001", add_effects(true)),
        // Section 5.3 p. 129 & section 16.14 p. 348: SR[CY] is set on unsigned
        // underflow/borrow (rA <u rB), opposite of ARM's not-borrow convention.
        alu_rrr(
            "l.sub",
            "00",
            "0010",
            vec![
                write_rd(sub(a(), b())),
                write_flag(REG_CY, unsigned_less_than(a(), b())),
                write_flag(REG_OV, sub_overflow(a(), b(), bool_const(false), 32)),
            ],
        ),
        alu_rrr("l.and", "00", "0011", vec![write_rd(and_expr(a(), b()))]),
        alu_rrr("l.or", "00", "0100", vec![write_rd(or_expr(a(), b()))]),
        alu_rrr("l.xor", "00", "0101", vec![write_rd(xor_expr(a(), b()))]),
        alu_rrr(
            "l.cmov",
            "00",
            "1110",
            vec![write_rd(select(read_flag(REG_F), a(), b()))],
        ),
        alu_rrr("l.mul", "11", "0110", signed_mul_effects()),
        alu_rrr("l.div", "11", "1001", signed_div_effects())
            .undefined_if(divides_by_zero(), DIVIDES_BY_ZERO)
            .undefined_if(quotient_overflows(), "it divides the smallest number by -1"),
        alu_rrr("l.divu", "11", "1010", unsigned_div_effects())
            .undefined_if(divides_by_zero(), DIVIDES_BY_ZERO),
        alu_rrr("l.mulu", "11", "1011", unsigned_mul_effects()),
        // Register shifts and rotate
        shift_rrr("l.sll", "0000", shift_left(a(), sh())),
        shift_rrr("l.srl", "0001", logical_shift_right(a(), sh())),
        shift_rrr("l.sra", "0010", arithmetic_shift_right(a(), sh())),
        shift_rrr("l.ror", "0011", rotate_right(a(), sh())),
        // Extends and bit search
        extend_rr(
            "l.exths",
            "0000",
            "1100",
            sign_extend(extract(a(), 15, 0), 32),
        ),
        extend_rr(
            "l.extbs",
            "0001",
            "1100",
            sign_extend(extract(a(), 7, 0), 32),
        ),
        extend_rr(
            "l.exthz",
            "0010",
            "1100",
            zero_extend(extract(a(), 15, 0), 32),
        ),
        extend_rr(
            "l.extbz",
            "0011",
            "1100",
            zero_extend(extract(a(), 7, 0), 32),
        ),
        extend_rr("l.extws", "0000", "1101", a()),
        extend_rr("l.extwz", "0001", "1101", a()),
        find_bit("l.ff1", "00", true),
        find_bit("l.fl1", "01", false),
    ];
    all.extend(set_flags());
    all
}

pub fn gpr(identifier: u8) -> ArchitecturalRegister {
    ArchitecturalRegister {
        identifier,
        identifier_width: GPR_IDENTIFIER_WIDTH as u8,
        width: 32,
    }
}

pub fn flag(identifier: u8) -> ArchitecturalRegister {
    ArchitecturalRegister {
        identifier,
        identifier_width: SPECIAL_IDENTIFIER_WIDTH as u8,
        width: 1,
    }
}

pub fn pc_register() -> ArchitecturalRegister {
    ArchitecturalRegister {
        identifier: REG_PC.0,
        identifier_width: SPECIAL_IDENTIFIER_WIDTH as u8,
        width: 32,
    }
}

/// ORBIS32 with `r1` as a downward-growing stack pointer and separate flag
/// registers `SR[F]`, `SR[CY]`, `SR[OV]`.
pub fn isa() -> ISA {
    let registers = (0..32)
        .map(gpr)
        .chain([flag(REG_F.0), flag(REG_CY.0), flag(REG_OV.0)])
        .collect();
    ISA {
        registers,
        instructions: instructions(),
        sp: StackPointer {
            register: gpr(REG_SP.0),
            stack_size: 32,
            direction: StackDirection::Downwards,
        },
        pc: pc_register(),
    }
}
