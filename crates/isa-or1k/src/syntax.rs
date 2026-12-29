//! Assembly syntax of the ORBIS32 instructions in [`crate::definitions::isa`].
//!
//! Source: the "Format" line of each instruction in section 5.3 of the manual.
use isa_spec::syntax::{Alias, AsmForm, Gap, Operand, OperandKind, Syntax};

fn forms() -> Vec<AsmForm> {
    let register = Operand::register;
    let immediate = |name, signed| Operand::immediate(name, signed, ["imm"]);
    let target = Operand::new("target", OperandKind::PcRelative { offset: 0 }, ["imm"]);
    let store_offset = Operand::immediate("offset", true, ["imm_15_11", "imm_10_0"]);
    let groups = [
        (
            "add addc sub and or xor cmov mul mulu div divu sll srl sra ror",
            "$rd, $ra, $rb",
            vec![register("rd"), register("ra"), register("rb")],
        ),
        (
            "addi addic xori muli",
            "$rd, $ra, $imm",
            vec![register("rd"), register("ra"), immediate("imm", true)],
        ),
        (
            "andi ori",
            "$rd, $ra, $imm",
            vec![register("rd"), register("ra"), immediate("imm", false)],
        ),
        (
            "slli srli srai rori",
            "$rd, $ra, $shamt",
            vec![
                register("rd"),
                register("ra"),
                Operand::immediate("shamt", false, ["shamt"]),
            ],
        ),
        (
            "exths extbs exthz extbz extws extwz ff1 fl1",
            "$rd, $ra",
            vec![register("rd"), register("ra")],
        ),
        (
            "sfeq sfne sfgtu sfgeu sfltu sfleu sfgts sfges sflts sfles",
            "$ra, $rb",
            vec![register("ra"), register("rb")],
        ),
        (
            "sfeqi sfnei sfgtui sfgeui sfltui sfleui sfgtsi sfgesi sfltsi sflesi",
            "$ra, $imm",
            vec![register("ra"), immediate("imm", true)],
        ),
        (
            "lwz lws lbz lbs lhz lhs",
            "$rd, $offset($ra)",
            vec![register("rd"), immediate("offset", true), register("ra")],
        ),
        (
            "sw sb sh",
            "$offset($ra), $rb",
            vec![store_offset, register("ra"), register("rb")],
        ),
        ("j jal bf bnf", "$target", vec![target.low_zeros(2)]),
        ("jr jalr", "$rb", vec![register("rb")]),
        (
            "movhi",
            "$rd, $imm",
            vec![register("rd"), immediate("imm", false)],
        ),
    ];
    let mut forms = vec![];
    for (names, text, operands) in groups {
        for name in names.split(' ') {
            forms.push(AsmForm::new(
                name.to_uppercase(),
                (&format!("l.{name}"), "base"),
                format!("l.{name} {text}"),
                operands.clone(),
            ));
        }
    }
    let nop = |name: &str| {
        let number = immediate("imm", false);
        AsmForm::new(name, ("l.nop", "base"), "l.nop $imm", [number])
    };
    // Both have the number as an operand, so that `0x0` also means a plain NOP.
    let not_zero = (0..16).map(|one| format!("{}1{}", "x".repeat(one), "x".repeat(15 - one)));
    forms.push(not_zero.fold(nop("NOP"), |form, value| form.except("imm", &value)));
    // Section 5.3, p. 93: the number can be a message to a simulator.
    let effect = "can have a meaning in a simulator, such as ending the program";
    let zero = "0".repeat(16);
    forms.push(nop("NOP_K").except("imm", &zero).side_effects(effect));
    forms
}

/// Syntax of [`crate::definitions::isa`].
pub fn syntax() -> Syntax {
    Syntax {
        comment: "#".into(),
        forms: forms(),
        aliases: vec![Alias::new("l.nop", "NOP", "0").preferred()],
        gaps: vec![Gap::new(
            ("l.adrp", "base"),
            "names a page relative to its own, which no operand kind describes; \
             l.movhi and l.ori build any address",
        )],
        ..Default::default()
    }
}
