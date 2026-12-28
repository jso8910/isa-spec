//! Assembly syntax of the Lanai instructions in [`crate::definitions::isa`].
//!
//! Sources: "The Lanai Assembler" in the manual, and LLVM's Lanai target.
//! Where they differ, the spelling is LLVM's.
//!
//! # Names of forms
//!
//! `MNEMONIC[S]_FORMAT[_MODE][_PC][_COND]`
//!
//! | Part | Meaning |
//! |---|---|
//! | `S` | Sets the flags |
//! | `_RI_LO`, `_RI_HI` | With a constant in the low or high half |
//! | `_RI` | Shift by a constant |
//! | `_R` | With two registers |
//! | `_RM`, `_SPLS` | Address is a register plus a constant of 16 or 10 bits |
//! | `_RRM`, `_RRM_SH` | Address is an operation or a shift of two registers |
//! | `_SLS` | Address is a constant |
//! | `_ZERO` | Address is one register |
//! | `_PRE`, `_POST` | Updates the base before or after the access |
//! | `_PC` | Jumps |
//! | `_COND` | Has a condition as an operand |
//!
//! Each conditional branch has a form of its own, from `BT` (always) to `BLE`.
//! `SEL` and `SCC` always write a register, and have a condition as an operand.
//!
//! # LLVM's other spellings
//!
//! LLVM prints more encodings as `mov` or `bt`, which leaves some texts with
//! several meanings. `mov 1, %r3` could be `add %r0, 1, %r3` or the instruction
//! SLI. The table has only the aliases that keep each text unambiguous, and
//! writes the other encodings plainly.
use isa_spec::syntax::{Alias, AsmForm, Gap, Operand, OperandKind, Syntax};

/// In the order of `DDDI`.
const CONDITIONS: [&str; 16] = [
    "t", "f", "ugt", "ule", "ult", "uge", "ne", "eq", "vc", "vs", "pl", "mi", "ge", "lt", "gt",
    "le",
];
/// Suffixes of form names and mnemonics, and the values of `F`.
const FLAGS: [(&str, &str, &str); 2] = [("", "", "0"), ("S", ".f", "1")];
const ALU_OPS: [&str; 7] = ["add", "addc", "sub", "subb", "and", "or", "xor"];
const SHIFTS: [(&str, u32); 2] = [("sh", 0b10000), ("sha", 0b11000)];
const PC: &str = "00010";
const ZERO: &str = "00000";

fn names<'a>(
    name: &str,
    fields: &[&str],
    names: impl IntoIterator<Item = (u32, &'a str)>,
) -> Operand {
    let names = names.into_iter().map(|(value, name)| (value, name.into()));
    Operand::new(
        name,
        OperandKind::Names(names.collect()),
        fields.iter().copied(),
    )
}

/// Every condition from the given one on.
fn condition(first: usize) -> Operand {
    names("cond", &["ddd", "i"], (0..).zip(CONDITIONS).skip(first))
}

fn constants(table: &mut Syntax) {
    let register = Operand::register;
    for op in ALU_OPS {
        let isa_name = format!("{op}_ri");
        let encoding = (isa_name.as_str(), "base");
        // The value of the other half, and the half that LLVM does not use for a
        // constant equal to it, whose text is the same for both.
        let (kind, other_half, unused, unused_h) = match op {
            "and" => (OperandKind::OnesElsewhere, "1111111111111111", "LO", "0"),
            _ => (
                OperandKind::Immediate { signed: false },
                "0000000000000000",
                "HI",
                "1",
            ),
        };
        for (s, f, set_flags) in FLAGS {
            for (half, h, low_zeros) in [("LO", "0", 0), ("HI", "1", 16)] {
                let imm = Operand::new("imm", kind.clone(), ["imm"]).low_zeros(low_zeros);
                let form = AsmForm::new(
                    format!("{}{s}_RI_{half}", op.to_uppercase()),
                    encoding,
                    format!("{op}{f} $rs1, $imm, $rd"),
                    [register("rs1"), imm, register("rd")],
                );
                let form = form.fix("f", set_flags).fix("h", h);
                table.forms.push(match half == unused {
                    true => form.except("imm", other_half),
                    false => form,
                });
            }
        }
        let gap = Gap::new(
            encoding,
            "LLVM writes the same constant with the other half",
        );
        table
            .gaps
            .push(gap.fix("h", unused_h).fix("imm", other_half));
    }
    for (op, _) in SHIFTS {
        for (s, f, set_flags) in FLAGS {
            let form = AsmForm::new(
                format!("{}{s}_RI", op.to_uppercase()),
                (&format!("{op}_ri"), "base"),
                format!("{op}{f} $rs1, $imm, $rd"),
                [
                    register("rs1"),
                    Operand::immediate("imm", true, ["imm"]),
                    register("rd"),
                ],
            );
            table.forms.push(form.fix("f", set_flags));
        }
    }
    let imm = Operand::immediate("imm", false, ["msb", "lsb"]);
    table.forms.push(AsmForm::new(
        "SLI",
        ("sli", "base"),
        "mov $imm, $rd",
        [imm, register("rd")],
    ));
    // Not all zeros, which the manual also calls a no-op. This is LLVM's.
    let nop = Alias::new("nop", "ADD_RI_LO", "0 1 0");
    let mov = Alias::new("mov $imm, $rd", "AND_RI_LO", "1 imm rd");
    table.aliases.extend([nop.preferred(), mov.preferred()]);
}

fn registers(table: &mut Syntax) {
    let register = Operand::register;
    let shifts = SHIFTS.map(|(op, _)| op);
    for op in ALU_OPS.into_iter().chain(shifts) {
        let isa_name = format!("{op}_rr");
        let is_shift = shifts.contains(&op);
        for (s, f, set_flags) in FLAGS {
            let name = format!("{}{s}_R", op.to_uppercase());
            let mut operands = vec![register("rs1"), register("rs2")];
            let form = |suffix, encoding, text, operands: &[Operand]| {
                let encoding = (isa_name.as_str(), encoding);
                let form = AsmForm::new(
                    format!("{name}{suffix}"),
                    encoding,
                    format!("{op}{f}{text}"),
                    operands.to_vec(),
                )
                .fix("f", set_flags);
                if is_shift {
                    form
                } else {
                    form.fix("jjjjj", ZERO)
                }
            };
            let always = |form: AsmForm| form.fix("ddd", "000").fix("i", "0");
            let jump = form("_PC", "pc", " $rs1, $rs2, %pc", &operands);
            table.forms.push(always(jump).fix("rd", PC));
            operands.push(register("rd"));
            let plain = form("", "base", " $rs1, $rs2, $rd", &operands);
            table.forms.push(always(plain));
            operands.push(condition(2));
            let conditional = form("_COND", "base", ".${cond} $rs1, $rs2, $rd", &operands);
            table.forms.push(conditional);
        }
        let never = Gap::new(
            (&isa_name, "base"),
            "the condition `f` has the same text as the suffix for setting the flags",
        );
        let never = never.fix("ddd", "000").fix("i", "1");
        table.gaps.push(match is_shift {
            true => never,
            false => never.fix("jjjjj", ZERO),
        });
        if !is_shift {
            for form in ["base", "pc"] {
                table.gaps.push(ignored_operation(&isa_name, form));
            }
        }
    }
    let mov = Alias::new("mov $rs1, $rd", "ADD_R", "rs1 0 rd");
    let mov_pc = Alias::new("mov $rs1, %pc", "ADD_R_PC", "rs1 0");
    let jump = Alias::new("bt $rs2", "OR_R_PC", "0 rs2");
    table
        .aliases
        .extend([mov, mov_pc, jump].map(Alias::preferred));

    table.forms.push(
        AsmForm::new(
            "SEL",
            ("rr_select", "base"),
            "sel.${cond} $rs1, $rs2, $rd",
            [
                register("rs1"),
                register("rs2"),
                register("rd"),
                condition(0),
            ],
        )
        .fix("f", "0"),
    );
    for op in ["popc", "leadz", "trailz"] {
        let form = AsmForm::new(
            op.to_uppercase(),
            (op, "base"),
            format!("{op} $rs1, $rd"),
            [register("rs1"), register("rd")],
        );
        table.forms.push(form.fix("f", "0"));
    }
    for instruction in ["rr_select", "popc", "leadz", "trailz"] {
        let gap = Gap::new((instruction, "base"), "LLVM cannot set the flags here");
        table.gaps.push(gap.fix("f", "1"));
    }
}

fn ignored_operation(instruction: &str, form: &str) -> Gap {
    let reason = "JJJJJ has no effect except in shifts and select, and LLVM writes 0";
    Gap::new((instruction, form), reason).except("jjjjj", ZERO)
}

fn conditions(table: &mut Syntax) {
    for (index, name) in CONDITIONS.iter().enumerate() {
        let target = Operand::immediate("target", false, ["addr"]).low_zeros(2);
        table.forms.push(
            AsmForm::new(
                format!("B{}", name.to_uppercase()),
                ("br", "base"),
                format!("b{name} $target"),
                [target],
            )
            .fix("ddd", &format!("{:03b}", index / 2))
            .fix("i", &(index % 2).to_string()),
        );
    }
    table.forms.push(AsmForm::new(
        "SCC",
        ("scc", "base"),
        "s${cond} $rd",
        [Operand::register("rd"), condition(0)],
    ));
    table.gaps.push(Gap::new(
        ("brr", "base"),
        "the manual's `bt.r` is relative to the PC, but LLVM encodes r0 as the base, which \
         makes the target absolute. `br` reaches 32 MiB.",
    ));
}

/// Loads and stores that write their addresses in the same way.
struct Addressing<'a> {
    /// Prefix of the ISA's instruction names, and the form.
    group: &'a str,
    form: &'a str,
    suffix: &'a str,
    /// The field added to the base, and the value that adds nothing.
    offset: (&'a str, &'a str),
    /// Operands of the address, in the order of `texts`.
    operands: Vec<Operand>,
    /// One text for each of [`MODES`].
    texts: [&'a str; 4],
    /// Fields that have the same value in every form.
    fixed: &'a [(&'a str, &'a str)],
}

/// Suffixes of form names, `P`, and whether the base changes (`Q`).
const MODES: [(&str, &str, bool); 4] = [
    ("_ZERO", "0", false),
    ("", "1", false),
    ("_POST", "0", true),
    ("_PRE", "1", true),
];

/// One size of loads or stores.
struct Size<'a> {
    mnemonic: &'a str,
    /// The amount that `++` and `--` add to the base.
    step: i32,
    fixed: &'a [(&'a str, &'a str)],
}

fn memory(table: &mut Syntax, addressing: &Addressing, sizes: &[Size]) {
    let Addressing { group, form, .. } = *addressing;
    let (offset, zero) = addressing.offset;
    let fix = |form: AsmForm, fields: &[(&str, &str)]| {
        let fix = |form: AsmForm, &(field, value): &(&str, &str)| form.fix(field, value);
        fields.iter().fold(form, fix)
    };
    for size in sizes {
        let mnemonic = size.mnemonic;
        let kinds: &[_] = match mnemonic.starts_with("st") {
            true => &[("store", "")],
            false => &[("load", ""), ("load_pc", "_PC")],
        };
        for &(kind, pc) in kinds {
            // The register that is loaded or stored, around the address.
            let whole_text = |address: &str| match kind {
                "store" => format!("{mnemonic} $rd, {address}"),
                "load" => format!("{mnemonic} {address}, $rd"),
                _ => format!("{mnemonic} {address}, %pc"),
            };
            for ((mode, p, updates_base), text) in MODES.into_iter().zip(addressing.texts) {
                let mut operands = addressing.operands.clone();
                if mode == "_ZERO" {
                    operands.retain(|operand| operand.name != offset);
                }
                match kind {
                    "store" => operands.insert(0, Operand::register("rd")),
                    "load" => operands.push(Operand::register("rd")),
                    _ => {}
                }
                let base = mnemonic.to_uppercase().replace('.', "");
                let name = format!("{base}_{}{mode}{pc}", addressing.suffix);
                let instruction =
                    format!("{group}_{kind}{}", if updates_base { "_wb" } else { "" });
                let new = AsmForm::new(&name, (&instruction, form), whole_text(text), operands);
                let new = fix(fix(new.fix("p", p), addressing.fixed), size.fixed);
                let new = if pc.is_empty() {
                    new
                } else {
                    new.fix("rd", PC)
                };
                table.forms.push(match mode {
                    "_ZERO" => new.fix(offset, zero),
                    _ => new.except(offset, zero),
                });

                if updates_base && size.step != 0 {
                    for (sign, step) in [("++", size.step), ("--", -size.step)] {
                        let address = match mode {
                            "_PRE" => format!("[{sign}$rs1]"),
                            _ => format!("[$rs1{sign}]"),
                        };
                        let operands = match kind {
                            "store" => format!("rd {step} rs1"),
                            "load" => format!("{step} rs1 rd"),
                            _ => format!("{step} rs1"),
                        };
                        let alias = Alias::new(&whole_text(&address), &name, &operands);
                        table.aliases.push(alias.preferred());
                    }
                }
            }
        }
    }

    for kind in ["load", "load_pc", "store"] {
        let (plain, update) = (format!("{group}_{kind}"), format!("{group}_{kind}_wb"));
        let gap = |instruction, reason| Gap::new((instruction, form), reason);
        let ignored = "the offset has no effect, and LLVM writes 0";
        let same = "LLVM writes an offset of 0 without the addition";
        table.gaps.extend([
            gap(&plain, ignored).fix("p", "0").except(offset, zero),
            gap(&plain, same).fix("p", "1").fix(offset, zero),
            gap(&update, same).fix(offset, zero),
        ]);
    }
}

fn loads_and_stores(table: &mut Syntax) {
    let register = Operand::register;
    let size = |mnemonic, step, fixed| Size {
        mnemonic,
        step,
        fixed,
    };
    let constant = |group, suffix, zero| Addressing {
        group,
        form: "base",
        suffix,
        offset: ("imm", zero),
        operands: vec![Operand::immediate("imm", true, ["imm"]), register("rs1")],
        texts: ["0[$rs1]", "$imm[$rs1]", "$imm[$rs1*]", "$imm[*$rs1]"],
        fixed: &[],
    };
    memory(
        table,
        &constant("rm", "RM", "0000000000000000"),
        &[size("ld", 4, &[]), size("st", 4, &[])],
    );
    memory(
        table,
        &constant("spls", "SPLS", "0000000000"),
        &[
            size("ld.h", 2, &[("y", "0"), ("e", "0")]),
            size("uld.h", 2, &[("y", "0"), ("e", "1")]),
            size("ld.b", 1, &[("y", "1"), ("e", "0")]),
            size("uld.b", 1, &[("y", "1"), ("e", "1")]),
            size("st.h", 2, &[("y", "0"), ("e", "0")]),
            size("st.b", 1, &[("y", "1"), ("e", "0")]),
        ],
    );

    let registers = |form, suffix, op, fixed| Addressing {
        group: "rrm",
        form,
        suffix,
        offset: ("rs2", ZERO),
        operands: vec![register("rs1"), op, register("rs2")],
        texts: [
            "[$rs1 $op %r0]",
            "[$rs1 $op $rs2]",
            "[$rs1* $op $rs2]",
            "[*$rs1 $op $rs2]",
        ],
        fixed,
    };
    let words = [
        size("ld", 0, &[("yl", "01"), ("e", "0")]),
        size("uld", 0, &[("yl", "01"), ("e", "1")]),
        size("st", 0, &[("yl", "01"), ("e", "0")]),
    ];
    let shift = names("op", &["jjjjj"], SHIFTS.map(|(op, value)| (value, op)));
    memory(table, &registers("shift", "RRM_SH", shift, &[]), &words);
    let parts = [
        size("ld.h", 0, &[("yl", "00"), ("e", "0")]),
        size("uld.h", 0, &[("yl", "00"), ("e", "1")]),
        size("ld.b", 0, &[("yl", "10"), ("e", "0")]),
        size("uld.b", 0, &[("yl", "10"), ("e", "1")]),
        size("st.h", 0, &[("yl", "00"), ("e", "0")]),
        size("st.b", 0, &[("yl", "10"), ("e", "0")]),
    ];
    let op = names("op", &["bbb"], (0..).zip(ALU_OPS));
    let sizes: Vec<_> = words.into_iter().chain(parts).collect();
    memory(
        table,
        &registers("alu", "RRM", op, &[("jjjjj", ZERO)]),
        &sizes,
    );

    for kind in ["load", "load_pc", "store"] {
        for update in ["", "_wb"] {
            let rrm = format!("rrm_{kind}{update}");
            table.gaps.push(ignored_operation(&rrm, "alu"));
            let reason = "a shift accesses a word whatever YL says, and only 01 spells a word";
            let gap = Gap::new((&rrm, "shift"), reason);
            table.gaps.push(gap.except("yl", "01"));
            if kind == "store" {
                for (instruction, form) in [
                    (rrm.clone(), "alu"),
                    (rrm, "shift"),
                    (format!("spls_{kind}{update}"), "base"),
                ] {
                    let reason = "E has no effect on stores, and LLVM writes 0";
                    let gap = Gap::new((&instruction, form), reason);
                    table.gaps.push(gap.fix("e", "1"));
                }
            }
        }
    }

    let address = || Operand::immediate("addr", false, ["msb", "lsb"]);
    table.forms.extend([
        AsmForm::new(
            "LD_SLS",
            ("sls_load", "base"),
            "ld [$addr], $rd",
            [address(), register("rd")],
        ),
        AsmForm::new(
            "LD_SLS_PC",
            ("sls_load_pc", "base"),
            "ld [$addr], %pc",
            [address()],
        )
        .fix("rd", PC),
        AsmForm::new(
            "ST_SLS",
            ("sls_store", "base"),
            "st $rd, [$addr]",
            [register("rd"), address()],
        ),
    ]);
}

/// Syntax of [`crate::definitions::isa`].
pub fn syntax() -> Syntax {
    let mut table = Syntax {
        comment: "!".into(),
        register_prefix: "%".into(),
        ..Default::default()
    };
    constants(&mut table);
    registers(&mut table);
    conditions(&mut table);
    loads_and_stores(&mut table);
    table
}
