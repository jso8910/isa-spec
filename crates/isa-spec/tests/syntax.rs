//! Checks assembly syntax tables on small ISAs made for each case.
#![allow(clippy::unusual_byte_groupings)] // Digits are grouped by field.
use std::collections::HashSet;

use isa_spec::{
    bit::BitPattern,
    instruction_semantics::{
        Effect, concat, constant, equal, read_register, read_register_field, register_field,
    },
    isa_specification::{
        ArchitecturalRegister, ISA, Instruction, InstructionField, InstructionForm, Predicate,
        StackDirection, StackPointer, and, c, field_eq, field_in, fields_differ,
    },
    syntax::{
        Alias, AsmForm, Gap, NEGATIVE_ZERO, Operand,
        OperandKind::{self, *},
        OperandNames, ResolvedSyntax, Syntax,
    },
};

fn isa(instructions: impl IntoIterator<Item = Instruction>) -> ISA {
    let register = |identifier| ArchitecturalRegister {
        identifier,
        identifier_width: 3,
        width: 32,
    };
    ISA {
        registers: (0..7).map(register).collect(),
        instructions: instructions.into_iter().collect(),
        sp: StackPointer {
            register: register(6),
            stack_size: 32,
            direction: StackDirection::Downwards,
        },
        pc: register(7),
    }
}

fn instruction<const N: usize>(
    name: &str,
    when: Predicate,
    fields: [InstructionField; N],
) -> Instruction {
    let form = InstructionForm::new("base").fields(fields).when(when);
    Instruction::new(name, form.width()).form(form)
}

fn free(name: &str, width: usize) -> InstructionField {
    InstructionField::variable(name, width)
}

fn register(name: &str, width: usize) -> InstructionField {
    free(name, width).register_read()
}

fn names(names: &[(u32, &str)]) -> OperandKind {
    Names(names.iter().map(|&(v, n)| (v, n.to_owned())).collect())
}

fn table(forms: impl IntoIterator<Item = AsmForm>) -> Syntax {
    Syntax {
        comment: ";".into(),
        register_prefix: "%".into(),
        immediate_prefix: "#".into(),
        forms: forms.into_iter().collect(),
        ..Default::default()
    }
}

/// Registers 0 to 6 have names. Targets are shown as distances.
const NAMES: OperandNames = OperandNames {
    register: &|n| (n < 7).then(|| format!("r{n}")),
    target: &|distance| format!(".{distance:+}"),
};

/// Decodes and prints a word, and checks that encoding gives it back.
fn read(syntax: &ResolvedSyntax, bits: u64, width: usize) -> Result<(Vec<i64>, String), String> {
    let decoded = syntax.decode(bits, width)?;
    assert_eq!(syntax.encode(&decoded), Ok(bits));
    let text = syntax.format(&decoded, &NAMES)?;
    Ok((decoded.operands, text))
}

/// Tests an instruction with one operand. `widths` are those of its fields,
/// most significant first. The instruction has them in the opposite order.
///
/// `valid` lists fields' bits with their value and text, and `invalid` lists
/// values that cannot be encoded.
fn check_kind(
    kind: OperandKind,
    widths: &[usize],
    low_zeros: u8,
    valid: &[(u64, i64, &str)],
    invalid: &[(i64, &str)],
) {
    let field = match kind {
        Register => register,
        _ => free,
    };
    let fields: Vec<_> = ["a", "b", "c"].into_iter().zip(widths).collect();
    let reversed = fields
        .iter()
        .rev()
        .map(|(name, width)| field(name, **width));
    let form = InstructionForm::new("base").fields(reversed);
    let width = form.width();
    let isa = isa([Instruction::new("op", width).form(form)]);
    let operand = Operand::new("x", kind, fields.iter().map(|f| f.0)).low_zeros(low_zeros);
    let syntax = table([AsmForm::new("OP", ("op", "base"), "op $x", [operand])]);
    let syntax = syntax.resolve(&isa).unwrap();

    // The least significant field comes first in the instruction.
    let place = |mut raw: u64| {
        widths.iter().rev().fold(0, |bits, field| {
            let value = raw & ((1 << field) - 1);
            raw >>= field;
            bits << field | value
        })
    };
    for &(raw, value, text) in valid {
        let expected = (vec![value], format!("op {text}"));
        assert_eq!(read(&syntax, place(raw), width), Ok(expected));
        assert_eq!(syntax.forms[0].operands[0].encode(value), Ok(raw));
    }
    for &(value, problem) in invalid {
        let error = syntax.instruction("OP", &[value]).unwrap_err();
        assert_eq!(error, format!("OP: x {value} {problem}"));
    }

    // Every other word has its own text, except registers without a name.
    let mut texts = HashSet::new();
    for bits in 0..1 << width {
        match read(&syntax, bits, width) {
            Ok((_, text)) => assert!(texts.insert(text.clone()), "two words print `{text}`"),
            Err(e) if e == "x: register 7 has no name" => {}
            Err(e) => panic!("{bits:#x}: {e}"),
        }
    }
}

const RANGE: &str = "is out of range";

#[test]
fn registers_and_lists() {
    let valid = [(0, 0, "%r0"), (6, 6, "%r6")];
    check_kind(Register, &[1, 2], 0, &valid, &[(8, RANGE), (-1, RANGE)]);
    let valid = [(0, 0, ""), (1, 1, "%r0"), (70, 70, "%r1, %r2, %r6")];
    let invalid = [(128, RANGE), (-1, RANGE)];
    check_kind(RegisterList, &[7], 0, &valid, &invalid);
}

#[test]
fn immediates() {
    let valid = [(0, 0, "#0"), (15, 15, "#15")];
    let invalid = [(16, RANGE), (-1, RANGE)];
    check_kind(Immediate { signed: false }, &[4], 0, &valid, &invalid);

    let valid = [(31, 124, "#124"), (32, -128, "#-128"), (63, -4, "#-4")];
    let invalid = [
        (128, RANGE),
        (-132, RANGE),
        (i64::MIN, RANGE),
        (6, "is not a multiple of 4"),
    ];
    let signed = Immediate { signed: true };
    check_kind(signed, &[2, 1, 3], 2, &valid, &invalid);
}

/// As in ARM state, where a branch counts from two instructions ahead.
#[test]
fn branch_targets() {
    let valid = [(0, 8, ".+8"), (7, 36, ".+36"), (8, -24, ".-24")];
    let invalid = [
        (40, RANGE),
        (-28, RANGE),
        (i64::MIN, RANGE),
        (10, "is not 8 plus a multiple of 4"),
    ];
    let kind = PcRelative { offset: 8 };
    check_kind(kind, &[1, 3], 2, &valid, &invalid);
    // The offset need not be a multiple of the step.
    let kind = PcRelative { offset: 2 };
    check_kind(
        kind,
        &[4],
        2,
        &[(1, 6, ".+6")],
        &[(4, "is not 2 plus a multiple of 4")],
    );
}

#[test]
fn ones_outside_the_fields() {
    let problem = "does not have ones outside its fields";
    let valid = [
        (0, 0xffff_ff0f, "#4294967055"),
        (5, 0xffff_ff5f, "#4294967135"),
        (15, 0xffff_ffff, "#4294967295"),
    ];
    let invalid = [0x5f, 0xffff_ff50, 0xffff_f00f, -1, 0x1_ffff_ff5f];
    let invalid = invalid.map(|value| (value, problem));
    check_kind(OnesElsewhere, &[1, 3], 4, &valid, &invalid);
}

#[test]
fn sign_and_magnitude() {
    let valid = [
        (0x10, 0, "#0"),
        (0x1f, 30, "#30"),
        (0x0f, -30, "#-30"),
        (0, NEGATIVE_ZERO, "#-0"),
    ];
    let invalid = [(32, RANGE), (-32, RANGE), (3, "is not a multiple of 2")];
    check_kind(SignMagnitude, &[1, 4], 1, &valid, &invalid);
}

/// Every encoding prints as the rotated number or, if a smaller rotation gives
/// the same number, as two numbers.
#[test]
fn rotated_immediates() {
    let fields = [free("rotation", 4), free("value", 8)];
    let isa = isa([instruction("op", Predicate::Always, fields)]);
    let form = |name, kind| {
        let operand = Operand::new("x", kind, ["rotation", "value"]);
        AsmForm::new(name, ("op", "base"), "op $x", [operand])
    };
    let rotated = |signed| form("OP", Rotated { step: 2, signed });
    let explicit = form("EXPLICIT", ExplicitRotation { step: 2 });
    let number = |raw: u64| (raw as u32 & 0xff).rotate_right(raw as u32 >> 8 << 1);
    for signed in [false, true] {
        let syntax = table([rotated(signed), explicit.clone()]);
        let syntax = syntax.resolve(&isa).unwrap();
        for raw in 0..1 << 12 {
            let value = number(raw);
            let expected = if (0..raw >> 8).any(|n| (0..256).any(|v| number(n << 8 | v) == value)) {
                let text = format!("op #{}, #{}", raw & 0xff, raw >> 8 << 1);
                (vec![raw as i64], text)
            } else {
                let value = if signed {
                    (value as i32).into()
                } else {
                    value.into()
                };
                (vec![value], format!("op #{value}"))
            };
            assert_eq!(read(&syntax, raw, 12), Ok(expected), "{raw:#x}");
        }
        let sign_bit = if signed { 1 << 31 } else { -1 << 31 };
        for (name, value, problem) in [
            ("OP", 0x101, "is not a rotated immediate"),
            ("OP", 1 << 32, "is not a rotated immediate"),
            ("OP", sign_bit, "is not a rotated immediate"),
            ("EXPLICIT", 0x105, "has no larger rotation than it needs"),
            ("EXPLICIT", -1, "has no larger rotation than it needs"),
        ] {
            let error = syntax.instruction(name, &[value]).unwrap_err();
            assert_eq!(error, format!("{name}: x {value} {problem}"));
        }
        // 4 rotated by 2 bits is 1. 5 rotated by 2 bits needs its rotation.
        assert_eq!(syntax.forms[1].operands[0].encode(0x104), Ok(0x104));
    }
    // Neither kind may hide what the other one covers.
    for form in [rotated(true), explicit] {
        let error = table([form]).validate(&isa).unwrap_err();
        assert!(
            error.starts_with("op/base: no assembly syntax for "),
            "{error}"
        );
    }
}

#[test]
fn named_values() {
    let kind = names(&[(0, ""), (1, ", lsl #1"), (2, ", lsl #2"), (3, ", rrx")]);
    let valid = [(0, 0, ""), (3, 3, ", rrx")];
    let invalid = [(4, "has no name"), (-1, "has no name")];
    check_kind(kind, &[1, 1], 0, &valid, &invalid);
}

/// Load and store of one ARM-like ISA form, with a condition and a sign. The
/// addressing modes are forms, because their text differs.
fn load_store() -> (ISA, Syntax) {
    let allowed = and([
        field_in("cond", ["0x", "10"]),
        field_in("base", ["0xx", "10x", "110"]),
    ]);
    let fields = [
        free("cond", 2).merge_mode_uses(),
        c("01"),
        free("before", 1),
        free("up", 1),
        free("byte", 1),
        free("write", 1),
        free("load", 1),
        register("base", 3).merge_mode_uses(),
        register("data", 3).merge_mode_uses(),
        free("offset", 9),
    ];
    let isa = isa([instruction("transfer", allowed, fields)]);
    let mut forms = vec![];
    for (load, mnemonic) in [("0", "st"), ("1", "ld")] {
        for (before, write, mode, text) in [
            ("1", "0", "", "[$base, $offset]"),
            ("1", "1", "_PRE", "[$base, $offset]!"),
            ("0", "0", "_POST", "[$base], $offset"),
        ] {
            let operands = [
                Operand::new("cond", names(&[(0, "eq"), (1, "ne"), (2, "")]), ["cond"]),
                Operand::new("size", names(&[(0, ""), (1, "b")]), ["byte"]),
                Operand::new("data", Register, ["data"]),
                Operand::new("base", Register, ["base"]),
                Operand::new("offset", SignMagnitude, ["up", "offset"]),
            ];
            let form = AsmForm::new(
                format!("{}{mode}", mnemonic.to_uppercase()),
                ("transfer", "base"),
                format!("{mnemonic}${{size}}${{cond}} $data, {text}"),
                operands,
            );
            forms.push(
                form.fix("load", load)
                    .fix("before", before)
                    .fix("write", write),
            );
        }
    }
    let mut syntax = table(forms);
    let gap = Gap::new(("transfer", "base"), "needs a privileged mode");
    syntax.gaps.push(gap.fix("before", "0").fix("write", "1"));
    (isa, syntax)
}

#[test]
fn grouped_instructions_split_into_forms() {
    let (isa, syntax) = load_store();
    let syntax = syntax.resolve(&isa).unwrap();
    // cond 01 before up byte write load base data offset
    for (bits, form, text) in [
        (
            0b10_01_1_1_0_0_1_001_010_000000100,
            "LD",
            "ld %r2, [%r1, #4]",
        ),
        (
            0b01_01_1_0_1_1_0_110_000_100000000,
            "ST_PRE",
            "stbne %r0, [%r6, #-256]!",
        ),
        (
            0b00_01_0_0_0_0_1_001_010_000000000,
            "LD_POST",
            "ldeq %r2, [%r1], #-0",
        ),
    ] {
        let decoded = syntax.decode(bits, 24).unwrap();
        assert_eq!(syntax.forms[decoded.form].form.name, form);
        assert_eq!(read(&syntax, bits, 24).unwrap().1, text);
    }
    for (bits, problem) in [
        // The gap, then a condition and a base that the predicate excludes.
        (
            0b10_01_0_1_0_1_1_001_010_000000100,
            "(transfer/base) has no assembly syntax",
        ),
        (0b11_01_1_1_0_0_1_001_010_000000100, "is not an instruction"),
        (0b10_01_1_1_0_0_1_111_010_000000100, "is not an instruction"),
    ] {
        let error = syntax.decode(bits, 24).unwrap_err();
        assert_eq!(error, format!("{bits:#x} {problem}"));
    }
    let error = syntax.instruction("LD", &[2, 0, 2, 7, 4]).unwrap_err();
    assert_eq!(error, "LD: base cannot be register 7");
}

/// The first field of a value is the most significant, wherever it is.
#[test]
fn layouts_give_instruction_bits() {
    let fields = [c("1"), free("low", 2), register("r", 3), free("high", 2)];
    let isa = isa([instruction("op", Predicate::Always, fields)]);
    let operands = [
        Operand::new("r", Register, ["r"]),
        Operand::new("x", Immediate { signed: false }, ["high", "low"]).low_zeros(1),
    ];
    let syntax = table([AsmForm::new("OP", ("op", "base"), "op $r, $x", operands)]);
    let syntax = syntax.resolve(&isa).unwrap();
    let form = &syntax.forms[0];
    assert_eq!(form.pattern, BitPattern::parse("1xxxxxxx"));
    assert_eq!(form.operands[0].bits, [2, 3, 4]);
    assert_eq!(form.operands[1].bits, [5, 6, 0, 1]);
    assert_eq!(form.encode(&[5, 0b1001_0]), Ok(0b1_01_101_10));
    assert_eq!(form.decode(0b1_01_101_10), Ok(vec![5, 0b1001_0]));
    let error = form.decode(0b1_1_01_101_10).unwrap_err();
    assert_eq!(error, "OP: 0x1b6 is not an encoding of this form");
}

/// An operand's field can have constant bits, which limit its values.
#[test]
fn constant_bits_limit_operands() {
    let imm = InstructionField::named("imm", BitPattern::parse("1x0"));
    let isa = isa([instruction("op", Predicate::Always, [c("0"), imm])]);
    let operand = Operand::new("imm", Immediate { signed: false }, ["imm"]);
    let syntax = table([AsmForm::new("OP", ("op", "base"), "op $imm", [operand])]);
    let syntax = syntax.resolve(&isa).unwrap();
    for value in 0..8 {
        let bits = syntax.forms[0].encode(&[value]);
        let expected = match value {
            4 | 6 => Ok(value as u64),
            _ => Err(format!("OP: the ISA does not allow {value:#x}")),
        };
        assert_eq!(bits, expected);
    }
}

#[test]
fn instruction_widths_can_differ() {
    let wide = [c("1"), register("r", 3), c("000000000000"), free("imm", 32)];
    let isa = isa([
        instruction(
            "short",
            Predicate::Always,
            [c("0"), register("r", 3), c("000000000000")],
        ),
        instruction("wide", Predicate::Always, wide),
    ]);
    let r = || Operand::new("r", Register, ["r"]);
    let imm = Operand::new("imm", Immediate { signed: false }, ["imm"]);
    let syntax = table([
        AsmForm::new("CLEAR", ("short", "base"), "clear $r", [r()]),
        AsmForm::new("LOAD", ("wide", "base"), "load $r, $imm", [r(), imm]),
    ]);
    let syntax = syntax.resolve(&isa).unwrap();
    let text = |bits, width| read(&syntax, bits, width).map(|(_, text)| text);
    assert_eq!(text(0x3000, 16), Ok("clear %r3".into()));
    assert_eq!(
        text(0xb000_ffff_ffff, 48),
        Ok("load %r3, #4294967295".into())
    );
    assert!(text(0x3000, 48).is_err());
    assert!(text(0x3000, 32).is_err());
}

/// Two ISA forms may share a text when a register tells them apart.
#[test]
fn restricted_registers_separate_forms() {
    let move_to = |name, when| {
        let target = register("d", 3).merge_mode_uses();
        instruction(name, when, [c("0"), target, register("s", 3)])
    };
    let jump = move_to("jump", field_eq("d", "111"));
    let other = move_to("move", field_in("d", ["0xx", "10x", "110"]));
    let form = |name, instruction| {
        let operands = ["d", "s"].map(|field| Operand::new(field, Register, [field]));
        AsmForm::new(name, (instruction, "base"), "mov $d, $s", operands)
    };
    let syntax = table([form("MOVE", "move"), form("JUMP", "jump")]);
    syntax.validate(&isa([jump, other.clone()])).unwrap();
    let error = syntax.validate(&isa([move_to("jump", Predicate::Always), other]));
    let expected = "`mov <register>, <register>` is ambiguous between MOVE and JUMP";
    assert_eq!(error.unwrap_err(), expected);
}

/// Two forms may share a text if their numbers always differ. Compares the
/// table's answer with all values of small operands.
#[test]
fn numbers_separate_forms() {
    let kinds = [
        Immediate { signed: false },
        Immediate { signed: true },
        OnesElsewhere,
    ];
    let mut layouts = vec![];
    for kind in kinds {
        for (width, low_zeros) in (1..4).flat_map(|w| (0..4).map(move |z| (w, z))) {
            layouts.push((kind.clone(), width, low_zeros));
        }
    }
    let mut counts = [0, 0];
    for a in &layouts {
        for b in &layouts {
            // The first form leaves out one value.
            let except = format!("{:0width$b}", 0, width = a.1);
            let instruction = |name, width| {
                instruction(name, Predicate::Always, [c(&name[1..]), free("x", width)])
            };
            let isa = isa([instruction("i0", a.1), instruction("i1", b.1)]);
            let form = |name, instruction, (kind, _, zeros): &(OperandKind, usize, u8)| {
                let x = Operand::new("x", kind.clone(), ["x"]).low_zeros(*zeros);
                AsmForm::new(name, (instruction, "base"), "op $x", [x])
            };
            let mut syntax = table([form("A", "i0", a).except("x", &except), form("B", "i1", b)]);
            let gap = Gap::new(("i0", "base"), "excepted");
            syntax.gaps.push(gap.fix("x", &except));
            let values = |(kind, width, zeros): &(OperandKind, usize, u8), first: i64| {
                let value = |raw: i64| match kind {
                    OnesElsewhere => 0xffff_ffff & !(((1 << width) - 1) << zeros) | raw << zeros,
                    Immediate { signed: true } if raw >> (width - 1) == 1 => {
                        (raw - (1 << width)) << zeros
                    }
                    _ => raw << zeros,
                };
                (first..1 << width).map(value).collect::<HashSet<_>>()
            };
            let shared = !values(a, 1).is_disjoint(&values(b, 0));
            let expected = match shared {
                true => Err("`op <number>` is ambiguous between A and B".into()),
                false => Ok(()),
            };
            assert_eq!(syntax.validate(&isa), expected, "{a:?} {b:?}");
            counts[usize::from(shared)] += 1;
        }
    }
    assert!(counts.iter().all(|&count| count > 300), "{counts:?}");
}

#[test]
fn aliases_apply_only_to_their_instructions() {
    let fields = [register("d", 3), register("a", 3), free("imm", 2)];
    let isa = isa([instruction("add", Predicate::Always, fields)]);
    let operands = [
        Operand::new("d", Register, ["d"]),
        Operand::new("a", Register, ["a"]),
        Operand::new("imm", Immediate { signed: true }, ["imm"]),
    ];
    let mut syntax = table([AsmForm::new(
        "ADD",
        ("add", "base"),
        "add $d, $a, $imm",
        operands,
    )]);
    syntax.aliases = vec![
        Alias::new("dec $x", "ADD", "x x -1").preferred(),
        Alias::new("back $a, $$$d", "ADD", "d a -1").preferred(),
        Alias::new("keep $d", "ADD", "d d 0"),
    ];
    let syntax = syntax.resolve(&isa).unwrap();
    let mut seen = vec![];
    for operands in [[1, 1, -1], [1, 2, -1], [1, 1, 0], [1, 2, 0]] {
        let instruction = syntax.instruction("ADD", &operands).unwrap();
        let aliases: Vec<_> = syntax
            .aliases_of(&instruction)
            .map(|a| syntax.format_as(&a.text, &instruction, &NAMES).unwrap())
            .collect();
        seen.push((
            syntax.format(&instruction, &NAMES).unwrap(),
            aliases.join("; "),
        ));
    }
    let expected = [
        ("dec %r1", "dec %r1; back %r1, $%r1"),
        ("back %r2, $%r1", "back %r2, $%r1"),
        ("add %r1, %r1, #0", "keep %r1"),
        ("add %r1, %r2, #0", ""),
    ];
    assert_eq!(seen, expected.map(|(a, b)| (a.to_owned(), b.to_owned())));
}

/// Splits a register number, so that its fields differ from a whole one.
#[test]
fn split_registers_equal_whole_ones() {
    let fields = [register("top", 1), register("s", 3), register("rest", 2)];
    let isa = isa([instruction("inc", Predicate::Always, fields)]);
    let operands = [
        Operand::new("d", Register, ["top", "rest"]),
        Operand::new("s", Register, ["s"]),
    ];
    let mut syntax = table([AsmForm::new("INC", ("inc", "base"), "inc $d, $s", operands)]);
    syntax.aliases = vec![Alias::new("inc $d", "INC", "d d").preferred()];
    let syntax = syntax.resolve(&isa).unwrap();
    assert_eq!(read(&syntax, 0b1_101_01, 6).unwrap().1, "inc %r5");
}

/// The text of a list can equal that of a register, or of several.
#[test]
fn register_lists_can_be_ambiguous() {
    let validate = |list_text: &str, single_text: &str| {
        let list = [c("0"), free("list", 7)];
        let single = [c("10"), register("a", 3), register("b", 3)];
        let isa = isa([
            instruction("many", Predicate::Always, list),
            instruction("two", Predicate::Always, single),
        ]);
        let list = [Operand::new("list", RegisterList, ["list"])];
        let two = ["a", "b"].map(|field| Operand::new(field, Register, [field]));
        table([
            AsmForm::new("MANY", ("many", "base"), list_text, list),
            AsmForm::new("TWO", ("two", "base"), single_text, two),
        ])
        .validate(&isa)
    };
    validate("push {$list}", "push $a, $b").unwrap();
    let expected = "`push <register>, <register>` is ambiguous between MANY and TWO";
    assert_eq!(validate("push $list", "push $a, $b"), Err(expected.into()));
}

/// As with ARM's `push`, whose list needs two registers.
#[test]
fn aliases_can_need_several_registers() {
    let store = [c("0"), free("list", 7)];
    let single = [c("10000"), register("a", 3)];
    let isa = isa([
        instruction("many", Predicate::Always, store),
        instruction("one", Predicate::Always, single),
    ]);
    let list = Operand::new("list", RegisterList, ["list"]);
    let mut syntax = table([
        AsmForm::new("MANY", ("many", "base"), "store {$list}", [list]),
        AsmForm::new(
            "ONE",
            ("one", "base"),
            "store1 $a",
            [Operand::register("a")],
        ),
    ]);
    let push = Alias::new("push {$list}", "MANY", "list+").preferred();
    syntax.aliases = vec![push, Alias::new("push {$a}", "ONE", "a").preferred()];
    let resolved = syntax.resolve(&isa).unwrap();
    for (bits, text) in [
        (0b0_0000000, "store {}"),
        (0b0_0000100, "store {%r2}"),
        (0b0_0010100, "push {%r2, %r4}"),
        (0b0_1010100, "push {%r2, %r4, %r6}"),
        (0b10000_010, "push {%r2}"),
    ] {
        assert_eq!(read(&resolved, bits, 8).unwrap().1, text);
    }
    syntax.aliases[0] = Alias::new("push {$list}", "MANY", "list");
    let expected = "`push {<register>}` is ambiguous between MANY and ONE";
    assert_eq!(syntax.validate(&isa), Err(expected.into()));
}

/// `MUL` and `MULI` need `d` to differ from `s`, and `NEG` has the fixed `s` 2.
fn different_registers() -> (ISA, Syntax) {
    let fields = [free("op", 2), register("d", 3), register("s", 3)];
    let differ = and([field_in("op", ["0x", "10"]), fields_differ(["d", "s"])]);
    let isa = isa([instruction("mul", differ, fields)]);
    let [d, s] = ["d", "s"].map(Operand::register);
    let form = |name: &str, op, operands: &[Operand]| {
        let text: Vec<_> = operands.iter().map(|o| format!("${}", o.name)).collect();
        let text = format!("{} {}", name.to_lowercase(), text.join(", "));
        AsmForm::new(name, ("mul", "base"), text, operands.to_vec()).fix("op", op)
    };
    let syntax = table([
        form("MUL", "00", &[s.clone(), d.clone()]),
        form("MULH", "01", &[d.clone(), s]),
        form("NEG", "10", &[d]).fix("s", "010"),
    ]);
    let gap = Gap::new(("mul", "base"), "reserved").fix("op", "10");
    let gaps = vec![gap.except("s", "010")];
    (isa, Syntax { gaps, ..syntax })
}

#[test]
fn equal_registers_are_no_instruction() {
    let (isa, table) = different_registers();
    let syntax = table.resolve(&isa).unwrap();
    let pairs = [vec![[0, 1]], vec![[0, 1]], vec![]];
    assert!(syntax.forms.iter().map(|f| &f.distinct).eq(&pairs));
    for bits in 0..1 << 8 {
        let (op, d, s) = (bits >> 6, bits >> 3 & 7, bits & 7);
        let allowed = d != s && (op < 2 || op == 2 && s == 2);
        assert_eq!(syntax.decode(bits, 8).is_ok(), allowed, "{bits:#010b}");
        // `NEG` reads register 2 only, and no form has the last value of `op`.
        for (index, form) in syntax.forms.iter().enumerate() {
            let is_ours = allowed && index as u64 == op;
            assert_eq!(form.is_encoding(bits), is_ours, "{bits:#010b}");
        }
    }
    let mul = &syntax.forms[0];
    let matches = |word| {
        let word = BitPattern::parse(word);
        let mut patterns = mul.incomplete_patterns().iter();
        patterns.any(|pattern| pattern.covers(&word))
    };
    assert!(mul.is_encoding(0b00_001_010) && matches("00001010"));
    // The patterns cannot say that the registers are equal.
    assert!(!mul.is_encoding(0b00_001_001) && matches("00001001"));
    // Another form.
    assert!(!mul.is_encoding(0b01_001_010) && !matches("01001010"));
    // Too many bits.
    assert!(!mul.is_encoding(0b1_00_001_010));
    let error = |form, operands: &[i64]| syntax.instruction(form, operands).unwrap_err();
    assert_eq!(
        error("MUL", &[1, 1]),
        "MUL: s and d must be different registers"
    );
    assert_eq!(error("NEG", &[2]), "NEG: d cannot be register 2");
}

#[test]
fn bad_uses_of_different_registers_are_rejected() {
    let error = |change: &dyn Fn(&mut ISA, &mut Syntax)| {
        let (mut isa, mut syntax) = different_registers();
        change(&mut isa, &mut syntax);
        syntax.validate(&isa).unwrap_err()
    };
    // These need equal registers, by one name, by two numbers and by fixed fields.
    let none = "the ISA allows none of its encodings";
    for operands in ["a a", "3 3"] {
        let text = if operands == "3 3" { "sq" } else { "sq $a" };
        let message = error(&|_, s| s.aliases = vec![Alias::new(text, "MULH", operands)]);
        assert_eq!(message, format!("alias `{text}`: {none}"));
    }
    let message = error(&|_, s| {
        s.forms[2].operands.clear();
        s.forms[2].text = "neg".into();
        s.forms[2].fixed.push(pattern("d", "010"));
    });
    assert_eq!(message, format!("NEG: {none}"));
    // Only words without an instruction are left for this gap.
    let message = error(&|_, s| {
        let gap = Gap::new(("mul", "base"), "reserved").fix("op", "10");
        s.gaps.push(gap.fix("d", "010").fix("s", "010"));
    });
    assert_eq!(message, "mul/base: a declared gap matches nothing");
    // `d` names the registers from 8 on, so equal fields are different registers.
    let high = || concat([constant(1, 1), register_field("d")]);
    let in_effect = error(&|isa, _| {
        let value = read_register_field("s", 32);
        isa.instructions[0].effects = vec![Effect::write_register(high(), value)];
    });
    let in_undefined_case = error(&|isa, _| {
        let mul = isa.instructions.remove(0);
        let condition = equal(read_register(high(), 32), read_register_field("s", 32));
        isa.instructions
            .push(mul.undefined_if(condition, "they are equal"));
    });
    for message in [in_effect, in_undefined_case] {
        assert_eq!(
            message,
            "MUL: fields `d` and `s` must differ, but the effects do not use them for the same \
             registers"
        );
    }
    // The values of two numbers can differ although the fields are equal.
    let message = error(&|isa, s| {
        let field = &mut isa.instructions[0].forms[0].fields[2];
        *field = free("s", 3);
        for form in &mut s.forms[..2] {
            let operand = form.operands.iter_mut().find(|o| o.name == "s").unwrap();
            operand.kind = Immediate { signed: false };
        }
    });
    assert_eq!(
        message,
        "MUL: fields `d` and `s` must differ, so each must be fixed or a register operand"
    );
}

/// Two forms of the ISA, of which only the second needs registers that differ.
/// What the first one has beside it are words in which they are equal.
#[test]
fn equal_registers_can_be_another_instruction() {
    let same = InstructionForm::new("same").fields([c("00"), c("010"), c("010")]);
    let fields = [c("00"), register("d", 3), register("s", 3)];
    let differ = InstructionForm::new("differ").fields(fields);
    let forms = [same, differ.when(fields_differ(["d", "s"]))];
    let asm = |name: &str, isa_form, operands: &[Operand]| {
        let text = name.to_lowercase();
        let text = match operands {
            [] => text,
            _ => format!("{text} $d, $s"),
        };
        AsmForm::new(name, ("op", isa_form), text, operands.to_vec())
    };
    let [d, s] = ["d", "s"].map(Operand::register);
    let table = table([asm("SAME", "same", &[]), asm("DIFFER", "differ", &[d, s])]);
    // In both orders, because only one of the two forms has the rule.
    for reversed in [false, true] {
        let (mut forms, mut table) = (forms.clone(), table.clone());
        if reversed {
            forms.reverse();
            table.forms.reverse();
        }
        let [a, b] = forms;
        let isa = isa([Instruction::new("op", 8).form(a).form(b)]);
        table.validate(&isa).unwrap();
    }
}

/// Nothing is missing from a table that leaves out only words with equal fields.
#[test]
fn equal_registers_need_no_syntax() {
    let (isa, mut syntax) = different_registers();
    // `NEG` has the fixed `s` 2, so there is no instruction with `d` = 2.
    let neg = syntax.forms.pop().unwrap();
    let numbers = (0..8).filter(|number| *number != 2);
    syntax.forms.extend(numbers.map(|number| {
        let mut form = neg.clone().fix("d", &format!("{number:03b}"));
        form.operands.clear();
        (form.name, form.text) = (format!("NEG{number}"), format!("neg{number}"));
        form
    }));
    syntax.validate(&isa).unwrap();
}

/// Forms of one instruction must differ even if the ISA separates them badly.
#[test]
fn overlapping_isa_forms_are_rejected() {
    let any = InstructionForm::new("any").fields([c("0"), free("i", 3)]);
    let small = InstructionForm::new("small").fields([c("00"), free("j", 2)]);
    let isa = isa([Instruction::new("op", 4).form(any).form(small)]);
    let form = |name: &str, isa_form, field| {
        let operand = Operand::new("x", Immediate { signed: false }, [field]);
        AsmForm::new(
            name,
            ("op", isa_form),
            format!("{} $x", name.to_lowercase()),
            [operand],
        )
    };
    let syntax = table([form("ANY", "any", "i"), form("SMALL", "small", "j")]);
    let expected = "op: ANY and SMALL both encode 00xx";
    assert_eq!(syntax.validate(&isa), Err(expected.into()));
}

/// A valid table, for the errors below to break. `OR` and `XOR` split one ISA
/// form, `BRANCH` has a condition, and the ISA excludes `op` = 11 and `cond`
/// = 11. Mode 1 of `BRANCH` is a gap.
fn valid() -> (ISA, Syntax) {
    let alu = [
        c("0"),
        free("op", 2),
        register("d", 3),
        register("s", 3),
        free("imm", 3),
    ];
    let branch = [c("1"), free("cond", 2), free("mode", 1), free("off", 8)];
    let isa = isa([
        instruction("alu", field_in("op", ["0x"]), alu),
        instruction("branch", field_in("cond", ["0x", "10"]), branch),
    ]);
    let alu = |name: &str, op| {
        let operands = [
            Operand::new("d", Register, ["d"]),
            Operand::new("s", Register, ["s"]),
            Operand::new("imm", Immediate { signed: false }, ["imm"]),
        ];
        let text = format!("{} $d, $s, $imm", name.to_lowercase());
        AsmForm::new(name, ("alu", "base"), text, operands).fix("op", op)
    };
    let cond = names(&[(0, ""), (1, "ne"), (2, "eq")]);
    let operands = [
        Operand::new("cond", cond, ["cond"]),
        Operand::new("to", PcRelative { offset: 0 }, ["off"]),
    ];
    let branch = AsmForm::new("BRANCH", ("branch", "base"), "b${cond} $to", operands);
    let mut syntax = table([alu("OR", "00"), alu("XOR", "01"), branch.fix("mode", "0")]);
    syntax.aliases = vec![Alias::new("mv $d, $s", "OR", "d s 0")];
    let gap = Gap::new(("branch", "base"), "reserved");
    syntax.gaps = vec![gap.fix("mode", "1")];
    (isa, syntax)
}

type Change<'a> = &'a dyn Fn(&mut ISA, &mut Syntax);

/// Applies each change to the valid table and expects its error.
fn reject(cases: &[(&str, Change)]) {
    let (isa, syntax) = valid();
    syntax.validate(&isa).unwrap();
    for (expected, change) in cases {
        let (mut isa, mut syntax) = valid();
        change(&mut isa, &mut syntax);
        assert_eq!(syntax.validate(&isa), Err(expected.to_string()));
    }
}

fn pattern(field: &str, value: &str) -> (String, BitPattern) {
    (field.into(), BitPattern::parse(value))
}

#[test]
fn bad_selections_are_rejected() {
    reject(&[
        ("OR: two forms have this name", &|_, s| {
            s.forms[1].name = "OR".into()
        }),
        (
            "or: a name needs upper-case letters, digits and `_`",
            &|_, s| {
                s.forms[0].name = "or".into();
            },
        ),
        (
            "OR: the effect that the ISA does not describe has no text",
            &|_, s| s.forms[0].side_effects = Some(" ".into()),
        ),
        ("OR: the ISA has no form alu/bse", &|_, s| {
            s.forms[0].form = "bse".into()
        }),
        ("OR: the ISA has no form aluu/base", &|_, s| {
            s.forms[0].instruction = "aluu".into();
        }),
        ("OR: the ISA has two forms alu/base", &|isa, _| {
            isa.instructions[1].name = "alu".into();
        }),
        ("OR: the ISA has no field `opp` to fix", &|_, s| {
            s.forms[0].fixed[0].0 = "opp".into();
        }),
        ("OR: field `op` is fixed twice", &|_, s| {
            s.forms[0].fixed.push(pattern("op", "00"));
        }),
        ("OR: field `op` is xx, so it cannot be 000", &|_, s| {
            s.forms[0].fixed[0] = pattern("op", "000");
        }),
        ("OR: field `op` is fixed to more than one value", &|_, s| {
            s.forms[0].fixed[0] = pattern("op", "0x");
        }),
        ("OR: field `op` is 01, so it cannot be 00", &|isa, _| {
            isa.instructions[0].forms[0].fields[1].pattern = BitPattern::parse("01");
        }),
        (
            "OR: field `op` is neither fixed nor in an operand",
            &|_, s| {
                s.forms[0].fixed.clear();
            },
        ),
        ("OR: field `imm` is used twice", &|_, s| {
            s.forms[0].operands[2].fields.push("imm".into());
        }),
        ("OR: field `s` is used twice", &|_, s| {
            s.forms[0].fixed.push(pattern("s", "000"));
        }),
        ("OR: the ISA has no field `x` to fix", &|_, s| {
            s.forms[0].except.push(pattern("x", "0"));
        }),
        ("OR: no encoding has the excepted 01 in `op`", &|_, s| {
            s.forms[0].except.push(pattern("op", "01"));
        }),
        ("OR: the ISA allows none of its encodings", &|_, s| {
            s.forms[0].except.push(pattern("imm", "xxx"));
        }),
        ("OR: the ISA allows none of its encodings", &|_, s| {
            s.forms[0].fixed[0] = pattern("op", "11");
        }),
        ("OR: the ISA has two fields named `d`", &|isa, _| {
            isa.instructions[0].forms[0].fields[3].name = Some("d".into());
        }),
        (
            "OR: the ISA has an unnamed field with free bits",
            &|isa, _| {
                isa.instructions[0].forms[0].fields[1].name = None;
            },
        ),
        (
            "OR: instructions wider than 64 bits are not supported",
            &|isa, _| {
                isa.instructions[0].forms[0].fields.push(free("more", 60));
            },
        ),
    ]);
}

#[test]
fn bad_coverage_is_rejected() {
    reject(&[
        ("alu/base: no assembly syntax for 001xxxxxxxxx", &|_, s| {
            _ = s.forms.remove(1)
        }),
        ("alu/base: no assembly syntax for 000xxx101xxx", &|_, s| {
            s.forms[0].except.push(pattern("s", "101"));
        }),
        ("alu: OR and XOR both encode 000xxxxxxxxx", &|_, s| {
            s.forms[1].fixed[0] = pattern("op", "00");
        }),
        (
            "branch/base: no assembly syntax for 1100xxxxxxxx",
            &|_, s| {
                let Names(names) = &mut s.forms[2].operands[0].kind else {
                    unreachable!();
                };
                names.pop();
            },
        ),
        (
            "branch/base: no assembly syntax for 10x1xxxxxxxx",
            &|_, s| s.gaps.clear(),
        ),
        ("branch/base: a declared gap overlaps BRANCH", &|_, s| {
            s.gaps[0].fixed.clear()
        }),
        ("branch/base: a declared gap matches nothing", &|_, s| {
            s.gaps[0].fixed.push(pattern("cond", "11"));
        }),
        ("branch/base: a declared gap matches nothing", &|_, s| {
            s.gaps.push(s.gaps[0].clone());
        }),
        (
            "branch/base: no assembly syntax for 1101xxxxxxxx",
            &|_, s| s.gaps[0].except.push(pattern("cond", "10")),
        ),
        (
            "gap in branch/base: no encoding has the excepted 0 in `mode`",
            &|_, s| s.gaps[0].except.push(pattern("mode", "0")),
        ),
        ("gap in branch/base: no reason is given", &|_, s| {
            s.gaps[0].reason = " ".into()
        }),
        (
            "gap in none/base: the ISA has no form none/base",
            &|_, s| {
                s.gaps[0].instruction = "none".into();
            },
        ),
        (
            "gap in branch/base: the ISA has no field `x` to fix",
            &|_, s| {
                s.gaps[0].fixed[0].0 = "x".into();
            },
        ),
    ]);
}

#[test]
fn bad_operands_are_rejected() {
    fn operand(s: &mut Syntax, form: usize, kind: OperandKind) -> &mut Operand {
        let operand = s.forms[form].operands.last_mut().unwrap();
        operand.kind = kind;
        operand
    }
    reject(&[
        ("OR: operand `s`: the ISA has no field `t`", &|_, s| {
            s.forms[0].operands[1].fields = vec!["t".into()];
        }),
        ("OR: operand `imm`: no fields", &|_, s| {
            s.forms[0].operands[2].fields.clear()
        }),
        ("OR: operand `imm`: wider than 32 bits", &|_, s| {
            s.forms[0].operands[2].low_zeros = 30;
        }),
        (
            "OR: operand `imm`: field `imm` is not a register field in the ISA",
            &|_, s| {
                operand(s, 0, Register);
            },
        ),
        (
            "OR: operand `s`: field `s` is a register field in the ISA",
            &|_, s| {
                s.forms[0].operands[1].kind = Immediate { signed: false };
            },
        ),
        ("OR: operand `d`: this kind has no low zeros", &|_, s| {
            s.forms[0].operands[0].low_zeros = 1;
        }),
        ("OR: operand `imm`: this kind has no low zeros", &|_, s| {
            operand(s, 0, RegisterList).low_zeros = 1;
        }),
        (
            "OR: operand `imm`: needs a sign field of one bit, then a magnitude",
            &|_, s| {
                operand(s, 0, SignMagnitude);
            },
        ),
        (
            "OR: operand `imm`: needs a rotation field, then a value",
            &|_, s| {
                operand(
                    s,
                    0,
                    Rotated {
                        step: 2,
                        signed: false,
                    },
                );
            },
        ),
        (
            "BRANCH: operand `to`: rotations must be from 0 to at most 31 bits",
            &|_, s| {
                // Rotations by 0, 11, 22 and 33, the last of which is by 1.
                s.forms[2].operands.remove(0);
                operand(s, 2, ExplicitRotation { step: 11 }).fields =
                    vec!["cond".into(), "off".into()];
            },
        ),
        ("OR: two operands are named `d`", &|_, s| {
            s.forms[0].operands[1].name = "d".into();
        }),
        ("BRANCH: operand `cond`: no names", &|_, s| {
            s.forms[2].operands[0].kind = names(&[]);
        }),
        ("OR: operand `imm`: a value is too wide", &|_, s| {
            operand(s, 0, names(&[(8, "a")]));
        }),
        ("OR: operand `imm`: a value has two names", &|_, s| {
            operand(s, 0, names(&[(1, "a"), (1, "b")]));
        }),
        (
            "OR: operand `imm`: two values have the same name",
            &|_, s| {
                operand(s, 0, names(&[(1, "a"), (2, "a")]));
            },
        ),
        (
            "BRANCH: operand `cond`: the ISA does not allow `al` (3)",
            &|_, s| {
                s.forms[2].operands[0].kind = names(&[(0, ""), (1, "ne"), (2, "eq"), (3, "al")]);
            },
        ),
    ]);
}

#[test]
fn bad_text_is_rejected() {
    fn text(s: &mut Syntax, text: &str) {
        s.forms[0].text = text.into();
    }
    reject(&[
        ("the comment marker is empty", &|_, s| s.comment.clear()),
        ("`#` contains the comment marker", &|_, s| {
            s.comment = "#".into()
        }),
        ("OR: `; or ` contains the comment marker", &|_, s| {
            text(s, "; or $d, $s, $imm")
        }),
        (
            "BRANCH: operand `cond`: `a;` contains the comment marker",
            &|_, s| {
                s.forms[2].operands[0].kind = names(&[(0, "a;")]);
            },
        ),
        ("OR: \"or\\t\" contains a control character", &|_, s| {
            text(s, "or\t$d, $s, $imm")
        }),
        ("OR: the text uses `x`, which is not an operand", &|_, s| {
            text(s, "or $x")
        }),
        ("OR: the text does not use operand `imm`", &|_, s| {
            text(s, "or $d, $s")
        }),
        ("OR: the text uses `d` twice", &|_, s| {
            text(s, "or $d, $d, $s, $imm")
        }),
        ("OR: `${` is not closed", &|_, s| {
            text(s, "or ${d, $s, $imm")
        }),
        ("OR: the text uses ``, which is not an operand", &|_, s| {
            text(s, "or $ d")
        }),
        ("OR: the text must start with a mnemonic", &|_, s| {
            text(s, "$d = $s | $imm")
        }),
        ("OR: the text must start with a mnemonic", &|_, s| {
            text(s, " or $d, $s, $imm")
        }),
        ("BRANCH: nothing separates `mode` from `to`", &|_, s| {
            // `cond` is between them, but one of its names is empty.
            let mode = Operand::new("mode", Immediate { signed: false }, ["mode"]);
            s.forms[2].fixed.clear();
            s.forms[2].operands.push(mode);
            s.forms[2].text = "b $mode${cond}$to".into();
        }),
        ("OR: nothing separates `d` from `s`", &|_, s| {
            text(s, "or $d$s, $imm")
        }),
        (
            "`or <register>, <register>, <number>` is ambiguous between OR and XOR",
            &|_, s| {
                s.forms[1].text = s.forms[0].text.clone();
            },
        ),
        (
            "`bne <number>` is ambiguous between BRANCH and BRANCH",
            &|_, s| {
                // `b` + `ne` + `` and `b` + `` + `ne`.
                let suffix = names(&[(0, ""), (1, "ne")]);
                s.gaps.clear();
                s.forms[2].fixed.clear();
                s.forms[2]
                    .operands
                    .push(Operand::new("mode", suffix, ["mode"]));
                s.forms[2].text = "b${cond}${mode} $to".into();
            },
        ),
    ]);
}

#[test]
fn bad_aliases_are_rejected() {
    fn alias(s: &mut Syntax, text: &str, target: &str, operands: &str) {
        s.aliases = vec![Alias::new(text, target, operands)];
    }
    reject(&[
        ("alias `mv $d`: no form is named AND", &|_, s| {
            alias(s, "mv $d", "AND", "d d 0")
        }),
        ("alias `mv $d`: OR has 3 operands, 2 given", &|_, s| {
            alias(s, "mv $d", "OR", "d d")
        }),
        ("alias `mv $d`: imm 8 is out of range", &|_, s| {
            alias(s, "mv $d", "OR", "d d 8")
        }),
        (
            "alias `mv $d`: `d` is used for different operands",
            &|_, s| {
                alias(s, "mv $d", "OR", "d d d");
            },
        ),
        ("alias `mv $d`: `d` is not a register list", &|_, s| {
            alias(s, "mv $d", "OR", "d+ d 0")
        }),
        (
            "alias `mv $d`: the text does not use operand `s`",
            &|_, s| {
                alias(s, "mv $d", "OR", "d s 0");
            },
        ),
        (
            "alias `mv $d, $s`: the text uses `s`, which is not an operand",
            &|_, s| {
                alias(s, "mv $d, $s", "OR", "d d 0");
            },
        ),
        (
            "alias `mv $s`: the ISA allows none of its encodings",
            &|isa, s| {
                let form = &mut isa.instructions[0].forms[0];
                form.when = and([form.when.clone(), field_in("d", ["0xx", "10x", "110"])]);
                alias(s, "mv $s", "OR", "7 s 0");
            },
        ),
        (
            "`xor <register>, <register>, <number>` is ambiguous between XOR and OR",
            &|_, s| {
                alias(s, "xor $a, $b, $c", "OR", "a b c");
            },
        ),
    ]);
}
