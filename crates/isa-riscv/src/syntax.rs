//! Assembly syntax of RV32IM.
//!
//! Sources: the Unprivileged ISA manual for operand order and `fence`
//! operands, and the RISC-V Assembly Programmer's Manual for aliases.
//!
//! - `lui` and `auipc` take the upper 20 bits as a number from 0 to 0xfffff,
//!   not the address that they stand for.
//! - Pseudoinstructions that expand to several instructions are not aliases,
//!   so they are left out. `li` covers only constants that fit `addi`.
//! - The table matches [`crate::definitions::isa`], which has no `ecall` or
//!   `ebreak`. [`encoding_only`] has their syntax.
use isa_spec::syntax::{Alias, AsmForm, Operand, OperandKind, Syntax};

/// Every form here has the only form of the instruction it is named after.
fn form(
    instruction: &str,
    operand_text: &str,
    operands: impl IntoIterator<Item = Operand>,
) -> AsmForm {
    let mnemonic = instruction.replace('_', ".");
    AsmForm::new(
        instruction.to_uppercase(),
        (instruction, "base"),
        format!("{mnemonic} {operand_text}").trim_end(),
        operands,
    )
}

/// Branch offsets are multiples of two bytes.
fn target<'a>(fields: impl IntoIterator<Item = &'a str>) -> Operand {
    Operand::new("target", OperandKind::PcRelative { offset: 0 }, fields).low_zeros(1)
}

/// What a fence orders: device input and output, memory reads and writes.
fn fence_set(field: &str) -> Operand {
    let name = |set: u32| {
        let letters = [(8, 'i'), (4, 'o'), (2, 'r'), (1, 'w')];
        let named = letters.iter().filter(|(bit, _)| set & bit != 0);
        let text: String = named.map(|(_, letter)| letter).collect();
        (set, if text.is_empty() { "0".into() } else { text })
    };
    Operand::new(
        field,
        OperandKind::Names((0..16).map(name).collect()),
        [field],
    )
}

fn forms() -> Vec<AsmForm> {
    let mut forms = vec![];
    for name in [
        "add", "sub", "sll", "slt", "sltu", "xor", "srl", "sra", "or", "and", "mul", "mulh",
        "mulhsu", "mulhu", "div", "divu", "rem", "remu",
    ] {
        let operands = ["rd", "rs1", "rs2"].map(Operand::register);
        forms.push(form(name, "$rd, $rs1, $rs2", operands));
    }
    for (names, field, signed) in [
        (
            &["addi", "slti", "sltiu", "xori", "ori", "andi"][..],
            "imm",
            true,
        ),
        (&["slli", "srli", "srai"], "shamt", false),
    ] {
        for name in names {
            let value = Operand::immediate("imm", signed, [field]);
            let operands = [Operand::register("rd"), Operand::register("rs1"), value];
            forms.push(form(name, "$rd, $rs1, $imm", operands));
        }
    }
    for name in ["lb", "lh", "lw", "lbu", "lhu", "jalr"] {
        let offset = Operand::immediate("offset", true, ["imm"]);
        let operands = [Operand::register("rd"), offset, Operand::register("rs1")];
        forms.push(form(name, "$rd, $offset($rs1)", operands));
    }
    for name in ["sb", "sh", "sw"] {
        let offset = Operand::immediate("offset", true, ["imm_11_5", "imm_4_0"]);
        let operands = [Operand::register("rs2"), offset, Operand::register("rs1")];
        forms.push(form(name, "$rs2, $offset($rs1)", operands));
    }
    for name in ["beq", "bne", "blt", "bge", "bltu", "bgeu"] {
        let target = target(["imm_12", "imm_11", "imm_10_5", "imm_4_1"]);
        let operands = [Operand::register("rs1"), Operand::register("rs2"), target];
        forms.push(form(name, "$rs1, $rs2, $target", operands));
    }
    for name in ["lui", "auipc"] {
        let operands = [
            Operand::register("rd"),
            Operand::immediate("imm", false, ["imm_31_12"]),
        ];
        forms.push(form(name, "$rd, $imm", operands));
    }
    let far = target(["imm_20", "imm_19_12", "imm_11", "imm_10_1"]);
    forms.push(form("jal", "$rd, $target", [Operand::register("rd"), far]));
    let sets = ["pred", "succ"].map(fence_set);
    let effect = "keeps the memory and device accesses that `pred` and `succ` name \
                  in order, as other harts and devices see them";
    forms.push(form("fence", "$pred, $succ", sets).side_effects(effect));
    let effect = "keeps the memory accesses before and after it in order, as other harts \
                  see them, except that a load may still come before an earlier store";
    forms.push(form("fence_tso", "", []).side_effects(effect));
    forms
}

fn aliases() -> Vec<Alias> {
    // The first that applies is printed, so special cases come first.
    let preferred = [
        ("nop", "ADDI", "0 0 0"),
        ("li $rd, $imm", "ADDI", "rd 0 imm"),
        ("mv $rd, $rs", "ADDI", "rd rs 0"),
        ("not $rd, $rs", "XORI", "rd rs -1"),
        ("neg $rd, $rs", "SUB", "rd 0 rs"),
        ("zext.b $rd, $rs", "ANDI", "rd rs 255"),
        ("seqz $rd, $rs", "SLTIU", "rd rs 1"),
        ("snez $rd, $rs", "SLTU", "rd 0 rs"),
        ("sltz $rd, $rs", "SLT", "rd rs 0"),
        ("sgtz $rd, $rs", "SLT", "rd 0 rs"),
        ("beqz $rs, $target", "BEQ", "rs 0 target"),
        ("bnez $rs, $target", "BNE", "rs 0 target"),
        ("blez $rs, $target", "BGE", "0 rs target"),
        ("bgez $rs, $target", "BGE", "rs 0 target"),
        ("bltz $rs, $target", "BLT", "rs 0 target"),
        ("bgtz $rs, $target", "BLT", "0 rs target"),
        ("j $target", "JAL", "0 target"),
        ("jal $target", "JAL", "1 target"),
        ("ret", "JALR", "0 0 1"),
        ("jr $rs", "JALR", "0 0 rs"),
        ("jr $offset($rs)", "JALR", "0 offset rs"),
        ("jalr $rs", "JALR", "1 0 rs"),
        ("jalr $offset($rs)", "JALR", "1 offset rs"),
        ("jalr $rd, $rs", "JALR", "rd 0 rs"),
        ("fence", "FENCE", "15 15"),
        ("pause", "FENCE", "1 0"),
    ];
    // These only swap operands, so printing them would not be clearer.
    let accepted = [
        ("sgt $rd, $rs, $rt", "SLT", "rd rt rs"),
        ("sgtu $rd, $rs, $rt", "SLTU", "rd rt rs"),
        ("bgt $rs, $rt, $target", "BLT", "rt rs target"),
        ("ble $rs, $rt, $target", "BGE", "rt rs target"),
        ("bgtu $rs, $rt, $target", "BLTU", "rt rs target"),
        ("bleu $rs, $rt, $target", "BGEU", "rt rs target"),
    ];
    let alias = |(text, target, operands): &(&str, &str, &str)| Alias::new(text, target, operands);
    preferred
        .iter()
        .map(|entry| alias(entry).preferred())
        .chain(accepted.iter().map(alias))
        .collect()
}

/// Syntax of [`crate::definitions::isa`].
pub fn syntax() -> Syntax {
    Syntax {
        comment: "#".into(),
        forms: forms(),
        aliases: aliases(),
        ..Default::default()
    }
}

/// `ecall` and `ebreak`, for an ISA that includes
/// [`crate::definitions::encoding_only`] or a core profile that defines them.
pub fn encoding_only() -> Vec<AsmForm> {
    [
        ("ecall", "requests a service from the execution environment"),
        ("ebreak", "gives control to a debugger"),
    ]
    .map(|(name, effect)| form(name, "", []).side_effects(effect))
    .into()
}
