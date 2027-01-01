//! Google Lanai 32-bit instruction effects and encodings.
//!
//! Reference: Google, *Lanai Instruction Set* (public manual). Conventions:
//!
//! - General-purpose registers `r0`..`r31` have 5-bit identifiers. `r0` always
//!   reads 0 and `r1` always reads `0xffff_ffff`; writes to either are
//!   discarded in the effects, so neither appears in evaluated or analyzed
//!   accesses.
//! - `r2` is the program counter (`REG_PC`, identifier 2, 5-bit identifier
//!   width, 32-bit value). Reading it yields the instruction's own address
//!   (`pc_read_offset = 0`, manual "Instruction Interpretation"). The two low
//!   bits of every value written to it are cleared ("Registers").
//! - Condition flags `Z`, `N`, `V`, `C` are 1-bit registers with 6-bit
//!   identifiers `32..=35` outside the GPR space.
//! - Only bits marked `-` in the manual's "Concise Encoding Summary" are fixed
//!   at 0; bits described as irrelevant (such as `JJJJJ` when `BBB != 111`) are
//!   left free here and constrained in `syntax.rs`.
//! - Loads into `%pc`, and loads and stores that update their base, are separate
//!   instructions. See `loads_and_stores`.
//! - A load or store that updates its base register (`Q = 1`) cannot load or
//!   store it as well. The manual does not say which value would count. The base
//!   is not `%pc` either, because the manual does not mention such a jump.
//! - A load that updates its base cannot load its index `Rs2` either. The manual
//!   writes the load before the update, without saying whether the update uses the
//!   loaded value. This includes `r0` and `r1`, although a load into them changes
//!   nothing.
//! - A shift by 0 discards no bit, so it clears `C`. The logical operations clear
//!   `C` in RI but leave it alone in RR ("RI", "RR").
//! - The manual does not say how `popc`, `leadz` and `trailz` set the flags, so
//!   `F = 1` is an undefined case. The effects follow the logical operations of
//!   RI there. The count for zero is 32.
//! - A register shift by an amount that is not from -31 to 31 is undefined. It
//!   uses bits 31 and 4..0, so for example -32 shifts right by 32. This counts
//!   even if the condition of the instruction is false, because the manual does
//!   not limit it to a true one.
//! - If the condition of an RR instruction other than `select` is false, the flags
//!   that it would write are unknown afterwards. See `docs/restrictions.md`.

use isa_spec::instruction_semantics::{
    Effect, Expr, Register, add, add_carry_out, add_overflow, and_expr, arithmetic_shift_right,
    bool_const, concat, constant, count_ones, derived_value, equal, extract, field_is,
    fixed_register, immediate_field, logical_shift_right, not_expr, or_expr, read_fixed_register,
    read_memory, read_register_field, register_field, select, shift_left, sign_extend, sub,
    unsigned_less_than, xor_expr, zero_extend,
};
pub use isa_spec::isa_specification::decode_word;
use isa_spec::isa_specification::{
    ArchitecturalRegister, ISA, Instruction, InstructionField, InstructionForm, Predicate,
    StackDirection, StackPointer, and, c, dv, field_eq, field_in, fields_differ,
};

/// GPR identifiers are the 5-bit register fields of the encoding.
const GPR_IDENTIFIER_WIDTH: u16 = 5;
/// Condition flags use 6-bit identifiers outside the 5-bit GPR space.
const FLAG_IDENTIFIER_WIDTH: u16 = 6;

/// Hardwired zero register `r0`.
pub const REG_ZERO: Register = Register(0);
/// Hardwired all-ones register `r1` (`0xffff_ffff`).
pub const REG_ONES: Register = Register(1);
/// Program counter `r2` (`%pc`).
pub const REG_PC: Register = Register(2);
/// ABI stack pointer `r4` (`%sp`).
pub const REG_SP: Register = Register(4);
/// ABI frame pointer `r5` (`%fp`).
pub const REG_FP: Register = Register(5);
/// ABI return value register `r8` (`%rv`).
pub const REG_RV: Register = Register(8);
/// Reserved programmer-controlled register `r10` (`%rr1`).
pub const REG_RR1: Register = Register(10);
/// Reserved programmer-controlled register `r11` (`%rr2`).
pub const REG_RR2: Register = Register(11);
/// Register for constant addresses / call return address `r15` (`%rca`).
pub const REG_RCA: Register = Register(15);

/// Zero flag `Z`.
pub const REG_Z: Register = Register(32);
/// Negative flag `N`.
pub const REG_N: Register = Register(33);
/// Overflow flag `V`.
pub const REG_V: Register = Register(34);
/// Carry flag `C`.
pub const REG_C: Register = Register(35);

const PC_BITS: &str = "00010";
/// Disjoint 5-bit patterns matching every register except `r2` (`%pc`).
const NON_PC_PATTERNS: [&str; 5] = ["1xxxx", "01xxx", "001xx", "0000x", "00011"];
/// Disjoint 16-bit patterns for the defined RI shift range `-31..=31` (manual "RI").
const SHIFT_IMM_PATTERNS: [&str; 6] = [
    "00000000000xxxxx", // 0..=31
    "111111111111xxxx", // -16..=-1
    "1111111111101xxx", // -24..=-17
    "11111111111001xx", // -28..=-25
    "111111111110001x", // -30..=-29
    "1111111111100001", // -31
];
/// `JJJJJ` of the shifts in RR and RRM.
const LOGICAL_SHIFT: &str = "10000";
const ARITHMETIC_SHIFT: &str = "11000";

/// Lanai behaviors and encodings intentionally omitted from [`isa`], each with
/// the reason.
pub fn unsupported_by_spec() -> &'static [(&'static str, &'static str)] {
    &[
        (
            "unaligned_access_truncation",
            "hardware ignores low address bits on misaligned halfword/word accesses, \
             but machine() sets strict_alignment so compilers do not rely on it",
        ),
        (
            "ri_shift_out_of_range",
            "RI shift immediates outside -31..=31 are undefined by the manual",
        ),
        (
            "rr_cond_pc",
            "conditional RR instructions other than select with Rd = %pc are undefined \
             by the manual",
        ),
        (
            "rr_reserved_jjjjj",
            "RR special (BBB = 111) JJJJJ encodings other than 00000 (select), \
             10000 (sh), and 11000 (sha) are reserved by the manual",
        ),
        (
            "rrm_invalid_op_or_size",
            "RRM does not support select or other reserved JJJJJ values, and YL = 11 \
             for BBB != 111 is undefined by the manual",
        ),
        (
            "reserved_opcodes",
            "opcode 1101 with bits 1:0 = 00 and opcode 1111 with bits 17:15 = 111 \
             are not defined by the manual",
        ),
        (
            "undefined_pc_reads",
            "reading %pc inside a delay slot is undefined by the manual; Runner supplies the instruction's own address",
        ),
    ]
}

fn c32(value: u32) -> Expr {
    constant(value.into(), 32)
}

fn zext32(value: Expr) -> Expr {
    zero_extend(value, 32)
}

fn derived(name: &str) -> Expr {
    derived_value(name)
}

// Fields, most significant first in each form.

fn mode(name: &str, width: usize) -> InstructionField {
    InstructionField::variable(name, width).merge_mode_uses()
}

fn register(name: &str) -> InstructionField {
    mode(name, 5)
}

fn imm(name: &str, width: usize) -> InstructionField {
    InstructionField::variable(name, width).immediate()
}

/// The 21-bit constant of SLI and SLS.
fn constant_21() -> Expr {
    zext32(concat([immediate_field("msb"), immediate_field("lsb")]))
}

/// Value of the register named by `field`; `r0` reads 0 and `r1` reads
/// `0xffff_ffff` (manual "Registers").
fn read_gpr(field: &str) -> Expr {
    select(
        field_is(field, REG_ZERO.0.into(), GPR_IDENTIFIER_WIDTH),
        c32(0),
        select(
            field_is(field, REG_ONES.0.into(), GPR_IDENTIFIER_WIDTH),
            c32(u32::MAX),
            read_register_field(field, 32),
        ),
    )
}

/// Clears the low two bits when writing `r2` (`%pc`, manual "Registers").
fn mask_if_pc(field: &str, value: Expr) -> Expr {
    select(
        field_is(field, REG_PC.0.into(), GPR_IDENTIFIER_WIDTH),
        and_expr(value.clone(), c32(!3)),
        value,
    )
}

/// Writes register `field` when `guard` holds, discarding writes to `r0` and `r1`.
fn write_gpr_if(field: &str, guard: Expr, value: Expr) -> Effect {
    let writable = and_expr(
        not_expr(field_is(field, REG_ZERO.0.into(), GPR_IDENTIFIER_WIDTH)),
        not_expr(field_is(field, REG_ONES.0.into(), GPR_IDENTIFIER_WIDTH)),
    );
    Effect::write_register_if(
        and_expr(guard, writable),
        register_field(field),
        mask_if_pc(field, value),
    )
}

fn write_gpr(field: &str, value: Expr) -> Effect {
    write_gpr_if(field, bool_const(true), value)
}

fn read_flag(flag: Register) -> Expr {
    read_fixed_register(flag, FLAG_IDENTIFIER_WIDTH, 1)
}

/// New values of the flags. `None` leaves `C` alone.
struct Flags {
    z: Expr,
    n: Expr,
    v: Expr,
    c: Option<Expr>,
}

impl Flags {
    /// `Z` and `N` from the result, with `V` cleared.
    fn of(result: &Expr, c: Option<Expr>) -> Self {
        Self {
            z: equal(result.clone(), c32(0)),
            n: extract(result.clone(), 31, 31),
            v: bool_const(false),
            c,
        }
    }

    /// Updates the flags if `F` is set.
    fn effects(self) -> impl Iterator<Item = Effect> {
        self.effects_known_if(bool_const(true))
    }

    /// Updates the flags if `F` is set. If `known` is false, nobody knows what those
    /// that it would update hold then. The others stay.
    fn effects_known_if(self, known: Expr) -> impl Iterator<Item = Effect> {
        let updates = [
            (REG_Z, Some(self.z)),
            (REG_N, Some(self.n)),
            (REG_V, Some(self.v)),
            (REG_C, self.c),
        ];
        updates.into_iter().filter_map(move |(flag, value)| {
            let (guard, known) = (field_is("f", 1, 1), known.clone());
            let flag = fixed_register(flag, FLAG_IDENTIFIER_WIDTH);
            Some(Effect::write_register_known_if(guard, known, flag, value?))
        })
    }
}

/// Evaluates the 4-bit condition code `DDDI` (manual "Conditional Branch (BR)").
fn condition_holds() -> Expr {
    let z = read_flag(REG_Z);
    let n = read_flag(REG_N);
    let v = read_flag(REG_V);
    let carry = read_flag(REG_C);
    let base = [
        (0b000, bool_const(true)),                             // T / F
        (0b001, and_expr(carry.clone(), not_expr(z.clone()))), // HI / LS
        (0b010, not_expr(carry)),                              // CC / CS
        (0b011, not_expr(z.clone())),                          // NE / EQ
        (0b100, not_expr(v.clone())),                          // VC / VS
        (0b101, not_expr(n.clone())),                          // PL / MI
        (0b110, equal(n.clone(), v.clone())),                  // GE / LT
        (0b111, and_expr(equal(n, v), not_expr(z))),           // GT / LE
    ]
    .into_iter()
    .rev()
    .fold(bool_const(false), |acc, (ddd, expr)| {
        select(field_is("ddd", ddd, 3), expr, acc)
    });
    select(field_is("i", 1, 1), not_expr(base.clone()), base)
}

#[derive(Clone, Copy)]
enum AluOp {
    Add,
    Addc,
    Sub,
    Subb,
    And,
    Or,
    Xor,
}

/// Names, encodings (`AAA` in RI, `BBB` in RR and RRM) and meanings.
const ALU_OPS: [(&str, &str, AluOp); 7] = [
    ("add", "000", AluOp::Add),
    ("addc", "001", AluOp::Addc),
    ("sub", "010", AluOp::Sub),
    ("subb", "011", AluOp::Subb),
    ("and", "100", AluOp::And),
    ("or", "101", AluOp::Or),
    ("xor", "110", AluOp::Xor),
];

impl AluOp {
    /// The addends and carry of an arithmetic operation. By the manual ("RI"),
    /// `sub` is `a + ~b + 1` and `subb` is `a + ~b + C`. Its list of assembler
    /// instructions says `a - b + C` for `subb`, which is one more. LLVM agrees
    /// with "RI": `LanaiInstrInfo.td` uses `sub.f` for `subc` and `subb` for `sube`,
    /// the two halves of a longer subtraction, which the carry flag links.
    fn sum(self, a: Expr, b: Expr) -> Option<(Expr, Expr, Expr)> {
        let carry = read_flag(REG_C);
        match self {
            Self::Add => Some((a, b, bool_const(false))),
            Self::Addc => Some((a, b, carry)),
            Self::Sub => Some((a, not_expr(b), bool_const(true))),
            Self::Subb => Some((a, not_expr(b), carry)),
            Self::And | Self::Or | Self::Xor => None,
        }
    }

    fn result(self, a: Expr, b: Expr) -> Expr {
        match self {
            Self::Add => add(a, b),
            Self::Sub => sub(a, b),
            Self::Addc | Self::Subb => {
                let (a, b, carry) = self.sum(a, b).unwrap();
                add(add(a, b), zext32(carry))
            }
            Self::And => and_expr(a, b),
            Self::Or => or_expr(a, b),
            Self::Xor => xor_expr(a, b),
        }
    }

    /// `logical_carry` is the new `C` of an operation that is not arithmetic.
    /// The manual's sign rule for `V` holds for the two addends, so for `~b`
    /// when subtracting. `subb` never sets `Z`, for comparisons of 64 bits.
    fn flags(self, a: Expr, b: Expr, logical_carry: Option<Expr>) -> Flags {
        let mut flags = Flags::of(&self.result(a.clone(), b.clone()), logical_carry);
        if let Some((a, b, carry)) = self.sum(a, b) {
            flags.v = add_overflow(a.clone(), b.clone(), carry.clone(), 32);
            flags.c = Some(add_carry_out(a, b, carry, 32));
        }
        if let Self::Subb = self {
            flags.z = and_expr(read_flag(REG_Z), flags.z);
        }
        flags
    }
}

/// Shifts left by a signed 6-bit amount, or right if it is negative. Returns
/// the result and `C`: the last bit that a left shift discards, otherwise 0.
fn shift(a: Expr, amount: Expr, arithmetic: bool) -> (Expr, Expr) {
    let right = extract(amount.clone(), 5, 5);
    let amount = sign_extend(amount, 32);
    let opposite = sub(c32(0), amount.clone());
    let shift_right = match arithmetic {
        true => arithmetic_shift_right,
        false => logical_shift_right,
    };
    let result = select(
        right.clone(),
        shift_right(a.clone(), opposite),
        shift_left(a.clone(), amount.clone()),
    );
    // For an amount of 0 this shifts out every bit, which leaves 0.
    let discarded = logical_shift_right(a, sub(c32(32), amount));
    let carry = select(right, bool_const(false), extract(discarded, 0, 0));
    (result, carry)
}

/// Bits 31 and 4..0 of `Rs2` form the amount (manual "RR").
fn register_shift_amount(rs2: Expr) -> Expr {
    concat([extract(rs2.clone(), 31, 31), extract(rs2, 4, 0)])
}

const UNDEFINED_SHIFT: &str = "the shift amount in Rs2 is not from -31 to 31";

/// Whether the manual leaves a shift by this register undefined.
///
/// It says two things. "RR" uses bits 31 and 4..0 of `Rs2`, so that only -32
/// would be undefined. The description of `sh` and `sha` leaves the result
/// undefined for every value of `Rs2` that is not from -31 to 31. This follows
/// the second, which includes the first. The effects follow "RR".
fn is_undefined_shift(rs2: Expr) -> Expr {
    // From 0 to 62 after the addition, and more for every other value.
    unsigned_less_than(c32(62), add(rs2, c32(31)))
}

/// Register-Immediate ALU instruction (`0 | AAA | Rd | Rs1 | F | H | imm16`).
fn ri_alu(name: &str, aaa: &'static str, op: AluOp) -> Instruction {
    let other_half = constant(if let AluOp::And = op { 0xffff } else { 0 }, 16);
    let constant = select(
        field_is("h", 1, 1),
        concat([immediate_field("imm"), other_half.clone()]),
        concat([other_half, immediate_field("imm")]),
    );
    let form = InstructionForm::new("base")
        .fields([
            c("0"),
            c(aaa),
            register("rd").register_write(),
            register("rs1").register_read(),
            mode("f", 1),
            mode("h", 1),
            imm("imm", 16),
        ])
        .derived_value(dv("a", read_gpr("rs1")))
        .derived_value(dv("b", constant));
    let (a, b) = (derived("a"), derived("b"));
    Instruction::new(name, 32)
        .form(form)
        .effect(write_gpr("rd", op.result(a.clone(), b.clone())))
        .effects(op.flags(a, b, Some(bool_const(false))).effects())
}

/// Register-Immediate shift (`0111 | Rd | Rs1 | F | H | imm16`).
fn ri_shift(name: &str, h: &'static str, arithmetic: bool) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([
            c("0111"),
            register("rd").register_write(),
            register("rs1").register_read(),
            mode("f", 1),
            c(h),
            imm("imm", 16),
        ])
        .when(field_in("imm", SHIFT_IMM_PATTERNS))
        .derived_value(dv("a", read_gpr("rs1")));
    let amount = extract(immediate_field("imm"), 5, 0);
    let (result, carry) = shift(derived("a"), amount, arithmetic);
    Instruction::new(name, 32)
        .form(form)
        .effects(Flags::of(&result, Some(carry)).effects())
        .effect(write_gpr("rd", result))
}

/// Register Register (`1100 | Rd | Rs1 | F | I | Rs2 | BBB | JJJJJ | DDD`).
fn rr_form(name: &str, bbb: &'static str, jjjjj: InstructionField) -> InstructionForm {
    InstructionForm::new(name)
        .fields([
            c("1100"),
            register("rd").register_write(),
            register("rs1").register_read(),
            mode("f", 1),
            mode("i", 1),
            register("rs2").register_read(),
            c(bbb),
            jjjjj,
            mode("ddd", 3),
        ])
        .derived_value(dv("a", read_gpr("rs1")))
        .derived_value(dv("b", read_gpr("rs2")))
}

/// RR other than `select`. If the condition is false, `Rd` stays, but the flags that the
/// instruction would write are unknown: the sources do not agree whether they change. See
/// `docs/restrictions.md`.
///
/// The form `pc` jumps, which is defined only for the condition "always".
fn rr(
    name: &str,
    bbb: &'static str,
    jjjjj: InstructionField,
    result: Expr,
    flags: Flags,
) -> Instruction {
    let jump = and([
        field_eq("rd", PC_BITS),
        field_eq("ddd", "000"),
        field_eq("i", "0"),
    ]);
    Instruction::new(name, 32)
        .form(rr_form("base", bbb, jjjjj.clone()).when(field_in("rd", NON_PC_PATTERNS)))
        .form(rr_form("pc", bbb, jjjjj).when(jump))
        .effect(write_gpr_if("rd", condition_holds(), result))
        .effects(flags.effects_known_if(condition_holds()))
}

fn rr_alu(name: &str, bbb: &'static str, op: AluOp) -> Instruction {
    let (a, b) = (derived("a"), derived("b"));
    let result = op.result(a.clone(), b.clone());
    rr(name, bbb, mode("jjjjj", 5), result, op.flags(a, b, None))
}

fn rr_shift(name: &str, jjjjj: &'static str, arithmetic: bool) -> Instruction {
    let amount = register_shift_amount(derived("b"));
    let (result, carry) = shift(derived("a"), amount, arithmetic);
    let flags = Flags::of(&result, Some(carry));
    rr(name, "111", c(jjjjj), result, flags)
        .undefined_if(is_undefined_shift(derived("b")), UNDEFINED_SHIFT)
}

/// `select`, whose `Rd` may be `%pc` with any condition.
fn rr_select() -> Instruction {
    let result = select(condition_holds(), derived("a"), derived("b"));
    Instruction::new("rr_select", 32)
        .form(rr_form("base", "111", c("00000")))
        .effects(Flags::of(&result, None).effects())
        .effect(write_gpr("rd", result))
}

/// `POPC`, `LEADZ`, `TRAILZ` (`1101 | Rd | Rs1 | F | 0 | 0..0 | op`).
fn special_unary(name: &str, op: &'static str, result: Expr) -> Instruction {
    let form = InstructionForm::new("base")
        .fields([
            c("1101"),
            register("rd").register_write(),
            register("rs1").register_read(),
            mode("f", 1),
            c("000000000000000"),
            c(op),
        ])
        .derived_value(dv("a", read_gpr("rs1")));
    Instruction::new(name, 32)
        .form(form)
        .effects(Flags::of(&result, Some(bool_const(false))).effects())
        .effect(write_gpr("rd", result))
        .undefined_if(field_is("f", 1, 1), "it sets the flags (F is 1)")
}

fn leading_zeros(a: Expr) -> Expr {
    (0..32).fold(c32(32), |rest, bit| {
        select(extract(a.clone(), bit, bit), c32(31 - u32::from(bit)), rest)
    })
}

fn trailing_zeros(a: Expr) -> Expr {
    (0..32).rfold(c32(32), |rest, bit| {
        select(extract(a.clone(), bit, bit), c32(u32::from(bit)), rest)
    })
}

/// Conditional instructions (`1110 | DDD | fields | I`).
fn conditional(name: &str, fields: Vec<InstructionField>, effect: Effect) -> Instruction {
    let fields = [vec![c("1110"), mode("ddd", 3)], fields, vec![mode("i", 1)]].concat();
    let form = InstructionForm::new("base").fields(fields);
    Instruction::new(name, 32).form(form).effect(effect)
}

fn branch(name: &str, fields: Vec<InstructionField>, target: Expr) -> Instruction {
    let pc = fixed_register(REG_PC, GPR_IDENTIFIER_WIDTH);
    let effect = Effect::write_register_if(condition_holds(), pc, target);
    conditional(name, fields, effect)
}

/// Conditional absolute branch (`1110 | DDD | addr(23) | 0 | I`).
fn br() -> Instruction {
    let target = concat([immediate_field("addr"), constant(0, 2)]);
    branch("br", vec![imm("addr", 23), c("0")], zext32(target))
}

/// Conditional relative branch (`1110 | DDD | 10 | Rs1 | imm16 | 1 | I`).
fn brr() -> Instruction {
    let rs1 = register("rs1").register_read();
    let offset = concat([immediate_field("imm"), constant(0, 2)]);
    let target = add(read_gpr("rs1"), sign_extend(offset, 32));
    let fields = vec![c("10"), rs1, imm("imm", 16), c("1")];
    branch("brr", fields, and_expr(target, c32(!3)))
}

/// Conditional set (`1110 | DDD | 00 | Rd | 0..0 (16) | 1 | I`).
fn scc() -> Instruction {
    let rd = register("rd").register_write();
    let fields = vec![c("00"), rd, c("0000000000000000"), c("1")];
    conditional("scc", fields, write_gpr("rd", zext32(condition_holds())))
}

/// Special Load Immediate (`1111 | Rd | msb(5) | 10 | lsb(16)`).
fn sli() -> Instruction {
    let form = InstructionForm::new("base").fields([
        c("1111"),
        register("rd").register_write(),
        imm("msb", 5),
        c("10"),
        imm("lsb", 16),
    ]);
    Instruction::new("sli", 32)
        .form(form)
        .effect(write_gpr("rd", constant_21()))
}

/// Fields and predicate that tell the loads and stores of one group apart.
struct Access {
    store: InstructionField,
    updates_base: InstructionField,
    rd: InstructionField,
    rs1: InstructionField,
    is_store: bool,
    is_update: bool,
    /// Does not limit `Rs2`.
    allowed: Predicate,
}

/// The loads and stores of one group: `GROUP_load`, `GROUP_load_pc` and
/// `GROUP_store`, each again with `_wb` if the encoding can update the base.
///
/// They are separate instructions because loads into `%pc` have two delay
/// slots, and because without an update `Rs1` may be `%pc` in an instruction
/// that does not jump.
///
/// A store uses `%pc` in no field, because that is undefined ("Instruction
/// Interpretation"). A load can use it as a base that it does not update.
///
/// `forms` derives the address `ea` and, for `_wb`, the new base `updated`.
/// `sizes` lists conditions and widths. The last applies if no other does.
fn loads_and_stores(
    group: &str,
    can_update_base: bool,
    sizes: &[(Expr, u16)],
    forms: impl Fn(Access) -> Vec<InstructionForm>,
) -> Vec<Instruction> {
    let load = |width| {
        let raw = read_memory(derived("ea"), width);
        match width {
            32 => raw,
            _ => select(
                field_is("e", 1, 1),
                zext32(raw.clone()),
                sign_extend(raw, 32),
            ),
        }
    };
    let (last, others) = sizes.split_last().unwrap();
    let loaded = others.iter().rfold(load(last.1), |rest, (when, width)| {
        select(when.clone(), load(*width), rest)
    });
    let stored = sizes.iter().map(|(when, width)| {
        let value = extract(read_gpr("rd"), width - 1, 0);
        Effect::write_memory_if(when.clone(), derived("ea"), value, *width)
    });
    let stored: Vec<_> = stored.collect();

    let mut all = vec![];
    for (suffix, rd_allowed) in [
        ("load", field_in("rd", NON_PC_PATTERNS)),
        ("load_pc", field_eq("rd", PC_BITS)),
        ("store", field_in("rd", NON_PC_PATTERNS)),
    ] {
        for updates_base in [false, true] {
            if updates_base && !can_update_base {
                continue;
            }
            let is_store = suffix == "store";
            let mut effects = match is_store {
                true => stored.clone(),
                false => vec![write_gpr("rd", loaded.clone())],
            };
            if updates_base {
                effects.push(write_gpr("rs1", derived("updated")));
            }
            let mut allowed = vec![rd_allowed.clone()];
            // The manual does not say which value a loaded base would get, nor
            // clearly whether a store has the base from before.
            if updates_base {
                allowed.push(fields_differ(["rd", "rs1"]));
            }
            // Only these groups have a base register. The manual does not say
            // what an update of `%pc` by a load does.
            if can_update_base && (is_store || updates_base) {
                allowed.push(field_in("rs1", NON_PC_PATTERNS));
            }
            let (rd, rs1) = (register("rd"), register("rs1"));
            let access = Access {
                store: c(if is_store { "1" } else { "0" }),
                updates_base: c(if updates_base { "1" } else { "0" }),
                rd: match is_store {
                    true => rd.register_read(),
                    false => rd.register_write(),
                },
                rs1: match updates_base {
                    true => rs1.register_read_write(),
                    false => rs1.register_read(),
                },
                is_store,
                is_update: updates_base,
                allowed: and(allowed),
            };
            let name = format!("{group}_{suffix}{}", if updates_base { "_wb" } else { "" });
            let instruction = Instruction::new(name, 32).effects(effects);
            all.push(
                forms(access)
                    .into_iter()
                    .fold(instruction, |instruction, form| instruction.form(form)),
            );
        }
    }
    all
}

/// Adds `updated` and, by the manual's table of `PQ`, `ea`.
fn with_address(form: InstructionForm, updated: Expr) -> InstructionForm {
    form.derived_value(dv("updated", updated)).derived_value(dv(
        "ea",
        select(field_is("p", 1, 1), derived("updated"), read_gpr("rs1")),
    ))
}

fn base_plus_constant() -> Expr {
    add(read_gpr("rs1"), sign_extend(immediate_field("imm"), 32))
}

/// Register Memory (`100S | Rd | Rs1 | P | Q | imm16`).
fn rm_instructions() -> Vec<Instruction> {
    loads_and_stores("rm", true, &[(bool_const(true), 32)], |access| {
        let form = InstructionForm::new("base")
            .fields([
                c("100"),
                access.store,
                access.rd,
                access.rs1,
                mode("p", 1),
                access.updates_base,
                imm("imm", 16),
            ])
            .when(access.allowed);
        vec![with_address(form, base_plus_constant())]
    })
}

/// Register Register Memory
/// (`101S | Rd | Rs1 | P | Q | Rs2 | BBB | JJJJJ | YL | E`).
///
/// Shifts (`BBB = 111`) access a fullword whatever `YLE` says.
fn rrm_instructions() -> Vec<Instruction> {
    let sizes = [("is_byte", 8), ("is_half", 16), ("is_word", 32)];
    let sizes = sizes.map(|(name, width)| (derived(name), width));
    loads_and_stores("rrm", true, &sizes, |access| {
        let form = |name: &str, bbb, allowed: Vec<Predicate>| {
            let index = match (access.is_store, access.is_update) {
                (true, _) => vec![field_in("rs2", NON_PC_PATTERNS)],
                // The manual does not say whether the new base uses the loaded
                // value.
                (false, true) => vec![fields_differ(["rd", "rs2"])],
                (false, false) => vec![],
            };
            InstructionForm::new(name)
                .fields([
                    c("101"),
                    access.store.clone(),
                    access.rd.clone(),
                    access.rs1.clone(),
                    mode("p", 1),
                    access.updates_base.clone(),
                    register("rs2").register_read(),
                    bbb,
                    mode("jjjjj", 5),
                    mode("yl", 2),
                    mode("e", 1),
                ])
                .when(and([vec![access.allowed.clone()], index, allowed].concat()))
        };
        let with_size = |form: InstructionForm, [byte, half, word]: [Expr; 3]| {
            form.derived_value(dv("is_byte", byte))
                .derived_value(dv("is_half", half))
                .derived_value(dv("is_word", word))
        };

        let (a, b) = (read_gpr("rs1"), read_gpr("rs2"));
        let result = ALU_OPS.iter().fold(c32(0), |rest, &(_, bbb, op)| {
            let bbb = u128::from_str_radix(bbb, 2).unwrap();
            select(
                field_is("bbb", bbb, 3),
                op.result(a.clone(), b.clone()),
                rest,
            )
        });
        let alu = form(
            "alu",
            mode("bbb", 3),
            vec![
                field_in("bbb", ALU_OPS.map(|(_, bbb, _)| bbb)),
                field_in("yl", ["00", "01", "10"]),
            ],
        );
        let alu = with_size(
            with_address(alu, result),
            [0b10, 0b00, 0b01].map(|yl| field_is("yl", yl, 2)),
        );

        let shift = |arithmetic| shift(a.clone(), register_shift_amount(b.clone()), arithmetic).0;
        let result = select(field_is("jjjjj", 0b11000, 5), shift(true), shift(false));
        let shifts = field_in("jjjjj", [LOGICAL_SHIFT, ARITHMETIC_SHIFT]);
        let shift = with_size(
            with_address(form("shift", c("111"), vec![shifts]), result),
            [false, false, true].map(bool_const),
        )
        .undefined_if(is_undefined_shift(b), UNDEFINED_SHIFT);
        vec![alu, shift]
    })
}

/// Special Load/Store (`1111 | Rd | msb(5) | 0 | S | lsb(16)`).
fn sls_instructions() -> Vec<Instruction> {
    loads_and_stores("sls", false, &[(bool_const(true), 32)], |access| {
        let form = InstructionForm::new("base")
            .fields([
                c("1111"),
                access.rd,
                imm("msb", 5),
                c("0"),
                access.store,
                imm("lsb", 16),
            ])
            .when(access.allowed)
            .derived_value(dv("ea", constant_21()));
        vec![form]
    })
}

/// Special Part-Word Load/Store
/// (`1111 | Rd | Rs1 | 110 | Y | S | E | P | Q | imm10`).
fn spls_instructions() -> Vec<Instruction> {
    let sizes = [(1, 8), (0, 16)].map(|(y, width)| (field_is("y", y, 1), width));
    loads_and_stores("spls", true, &sizes, |access| {
        let form = InstructionForm::new("base")
            .fields([
                c("1111"),
                access.rd,
                access.rs1,
                c("110"),
                mode("y", 1),
                access.store,
                mode("e", 1),
                mode("p", 1),
                access.updates_base,
                imm("imm", 10),
            ])
            .when(access.allowed);
        vec![with_address(form, base_plus_constant())]
    })
}

/// Every supported Lanai instruction.
pub fn instructions() -> Vec<Instruction> {
    let mut all = vec![];
    for (name, bits, op) in ALU_OPS {
        all.push(ri_alu(&format!("{name}_ri"), bits, op));
        all.push(rr_alu(&format!("{name}_rr"), bits, op));
    }
    all.extend([
        ri_shift("sh_ri", "0", false),
        ri_shift("sha_ri", "1", true),
        rr_shift("sh_rr", LOGICAL_SHIFT, false),
        rr_shift("sha_rr", ARITHMETIC_SHIFT, true),
        rr_select(),
        special_unary("popc", "01", count_ones(derived("a"))),
        special_unary("leadz", "10", leading_zeros(derived("a"))),
        special_unary("trailz", "11", trailing_zeros(derived("a"))),
        br(),
        brr(),
        scc(),
        sli(),
    ]);
    all.extend(rm_instructions());
    all.extend(rrm_instructions());
    all.extend(sls_instructions());
    all.extend(spls_instructions());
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
        identifier_width: FLAG_IDENTIFIER_WIDTH as u8,
        width: 1,
    }
}

/// The four 1-bit condition flag registers (`Z`, `N`, `V`, `C`).
pub fn flags() -> [ArchitecturalRegister; 4] {
    [flag(REG_Z.0), flag(REG_N.0), flag(REG_V.0), flag(REG_C.0)]
}

/// Lanai ISA with `r4` (`%sp`) as a downward-growing stack pointer, `r2`
/// (`%pc`) in the general register file, and separate 1-bit flag registers.
pub fn isa() -> ISA {
    ISA {
        registers: (0..32).map(gpr).chain(flags()).collect(),
        instructions: instructions(),
        sp: StackPointer {
            register: gpr(REG_SP.0),
            stack_size: 32,
            direction: StackDirection::Downwards,
        },
        pc: gpr(REG_PC.0),
    }
}
