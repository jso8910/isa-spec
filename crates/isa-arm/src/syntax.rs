//! Assembly syntax of the ARM-state instructions in [`crate::definitions::isa`].
//!
//! Sources: the "Assembler syntax" section of each instruction in chapter 4 of
//! the ARM7TDMI Data Sheet, respelled in Arm's Unified Assembler Language (UAL)
//! as section 4.28 of the armasm User Guide describes. UAL puts the condition
//! last, as in `addseq` and `ldrbeq`, and writes `mov` with a shifted register
//! as a shift, as in `lsl r0, r1, #2`.
//!
//! # Names of forms
//!
//! `MNEMONIC[_OPERAND][_MODE][_PC][_COND]`, where the mnemonic includes the `S`
//! that sets the flags and the `B`, `H`, `SB`, `SH` or `T` of a load or store.
//!
//! | Part | Meaning |
//! |---|---|
//! | `_I` | The last operand is a number |
//! | `_IR` | It is a number and an explicit rotation, `#4, #2` |
//! | `_R` | It is a register. A load or store can also shift it by a number. |
//! | `_RSI`, `_RSR` | It is a register shifted by a number, or by a register |
//! | `_RRX` | It is a register rotated through the carry flag, which this reads |
//! | `_PRE`, `_POST` | The base register is updated before or after the access |
//! | `_PCREL` | The base register is the PC |
//! | `_WB` | A block transfer updates its base register |
//! | `_PC` | The destination is the PC, or the loaded list includes it |
//! | `_COND` | Has a condition other than "always" |
//!
//! `_COND` forms take the condition as their last operand. The others always
//! run. Only `b` has one form for each condition, such as `BEQ`, so that each
//! has one inverse.
use isa_spec::syntax::{Alias, AliasOperand, AsmForm, Gap, Operand, OperandKind, Syntax};

/// In the order of their encodings. 14 is "always" and 15 is reserved.
const CONDITIONS: [&str; 14] = [
    "eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le",
];
const ALWAYS: &str = "1110";
/// In the order of their encodings.
const SHIFTS: [&str; 4] = ["lsl", "lsr", "asr", "ror"];
const PC: &str = "1111";

fn names(field: &str, fields: &[&str], names: impl IntoIterator<Item = (u32, String)>) -> Operand {
    let kind = OperandKind::Names(names.into_iter().collect());
    Operand::new(field, kind, fields.iter().copied())
}

/// The register in field `{name}_addr`.
fn register(name: &str) -> Operand {
    Operand::new(name, OperandKind::Register, [&*format!("{name}_addr")])
}

/// Every shift of a register by a number, except `rrx`. An amount of 0 means
/// 32 for `lsr` and `asr`, no shift for `lsl`, and `rrx` for `ror`.
fn shifts() -> impl Iterator<Item = (u32, u32, String)> {
    (0..4u32).flat_map(|kind| {
        (0..32u32)
            .filter(move |&amount| amount != 0 || matches!(kind, 1 | 2))
            .map(move |amount| {
                let bits = if amount == 0 { 32 } else { amount };
                (kind, amount, format!("#{bits}"))
            })
    })
}

/// A shift by a number. `separator` is before it, and only a load or store may
/// leave the shift out.
fn shift(separator: &str, optional: bool) -> Operand {
    let none = optional.then(|| (0, String::new()));
    let shifts = shifts().map(|(kind, amount, text)| {
        let name = SHIFTS[kind as usize];
        (amount << 2 | kind, format!("{separator}{name} {text}"))
    });
    let fields = ["op2_imm_shift_amt", "op2_shift_type"];
    names("shift", &fields, none.into_iter().chain(shifts))
}

/// The always and the conditional version of an instruction. `form.text` has
/// the operands only.
fn with_condition(mnemonic: &str, form: AsmForm) -> [AsmForm; 2] {
    let mut conditional = form.clone();
    conditional.name += "_COND";
    conditional.text = format!("{mnemonic}${{cond}} {}", form.text);
    let conditions = (0..).zip(CONDITIONS.map(Into::into));
    let cond = names("cond", &["cond"], conditions);
    conditional.operands.push(cond);
    let mut always = form.fix("cond", ALWAYS);
    always.text = format!("{mnemonic} {}", always.text);
    [always, conditional]
}

fn fix_all(form: AsmForm, fixed: &[(&str, &str)]) -> AsmForm {
    fixed.iter().fold(form, |form, (name, v)| form.fix(name, v))
}

/// The last operand of a data-processing instruction, or of a load or store.
struct LastOperand {
    suffix: &'static str,
    /// Names the ISA form.
    isa_form: &'static str,
    /// UAL's mnemonic, if this operand changes it.
    mnemonic: Option<&'static str>,
    text: &'static str,
    operands: Vec<Operand>,
    fixed: Vec<(&'static str, &'static str)>,
}

impl LastOperand {
    fn new(
        suffix: &'static str,
        isa_form: &'static str,
        text: &'static str,
        operands: impl IntoIterator<Item = Operand>,
        fixed: &[(&'static str, &'static str)],
    ) -> Self {
        Self {
            suffix,
            isa_form,
            mnemonic: None,
            text,
            operands: operands.into_iter().collect(),
            fixed: fixed.to_vec(),
        }
    }
}

const NO_SHIFT: [(&str, &str); 2] = [("op2_imm_shift_amt", "00000"), ("op2_shift_type", "00")];
const RRX: [(&str, &str); 2] = [("op2_imm_shift_amt", "00000"), ("op2_shift_type", "11")];

/// `mov` differs because UAL gives each shift its own mnemonic. `signed` says
/// how LLVM prints a number with bit 31 set.
fn second_operands(is_mov: bool, signed: bool) -> Vec<LastOperand> {
    let number = |kind| Operand::new("imm", kind, ["imm_ror_amt", "imm8"]);
    let rotated = OperandKind::Rotated { step: 2, signed };
    let explicit = OperandKind::ExplicitRotation { step: 2 };
    let [imm, by_imm, by_register] = [
        "immediate",
        "register_immediate_shift",
        "register_shifted_register",
    ];
    let mut all = vec![
        LastOperand::new("_I", imm, "$imm", [number(rotated)], &[]),
        LastOperand::new("_IR", imm, "$imm", [number(explicit)], &[]),
        LastOperand::new("_R", by_imm, "$rm", [register("rm")], &NO_SHIFT),
    ];
    if !is_mov {
        let kinds = (0..).zip(SHIFTS.map(Into::into));
        let kind = names("shift", &["op2_shift_type"], kinds);
        let rm = || register("rm");
        all.extend([
            LastOperand::new("_RRX", by_imm, "$rm, rrx", [rm()], &RRX),
            LastOperand::new("_RSI", by_imm, "$rm, $shift", [rm(), shift("", false)], &[]),
            LastOperand::new(
                "_RSR",
                by_register,
                "$rm, $shift $rs",
                [rm(), kind, register("rs")],
                &[],
            ),
        ]);
        return all;
    }
    let mut add = |mnemonic, operand| {
        let mnemonic = Some(mnemonic);
        all.push(LastOperand {
            mnemonic,
            ..operand
        });
    };
    let rrx = LastOperand::new("", by_imm, "$rm", [register("rm")], &RRX);
    add("rrx", rrx);
    for (kind, bits) in (0..).zip(["00", "01", "10", "11"]) {
        let amounts = shifts().filter(|shift| shift.0 == kind);
        let amount = names(
            "amount",
            &["op2_imm_shift_amt"],
            amounts.map(|(_, amount, text)| (amount, text)),
        );
        let fixed = [("op2_shift_type", bits)];
        for (suffix, isa_form, text, by) in [
            ("_I", by_imm, "$rm, $amount", amount),
            ("_R", by_register, "$rm, $rs", register("rs")),
        ] {
            let operands = [register("rm"), by];
            let operand = LastOperand::new(suffix, isa_form, text, operands, &fixed);
            add(SHIFTS[kind as usize], operand);
        }
    }
    all
}

fn data_processing() -> Vec<AsmForm> {
    let groups = [
        (
            "arithmetic",
            &[
                ("sub", "0010"),
                ("rsb", "0011"),
                ("add", "0100"),
                ("adc", "0101"),
                ("sbc", "0110"),
                ("rsc", "0111"),
            ][..],
        ),
        (
            "logical",
            &[
                ("and", "0000"),
                ("eor", "0001"),
                ("orr", "1100"),
                ("bic", "1110"),
            ],
        ),
        ("move", &[("mov", "1101"), ("mvn", "1111")]),
        // These always set the flags, so their mnemonic has no `s`.
        (
            "test",
            &[
                ("tst", "1000"),
                ("teq", "1001"),
                ("cmp", "1010"),
                ("cmn", "1011"),
            ],
        ),
    ];
    let mut forms = vec![];
    for (group, (op, opcode)) in groups
        .iter()
        .flat_map(|(group, ops)| ops.iter().map(move |op| (*group, *op)))
    {
        let variants = [(false, false), (true, false), (false, true), (true, true)];
        for (set_flags, to_pc) in variants {
            let is_test = group == "test";
            if is_test && (set_flags, to_pc) != (true, false) {
                continue;
            }
            let s = if set_flags && !is_test { "s" } else { "" };
            let mut registers = vec![];
            let mut text = String::new();
            let mut fixed = vec![("data_proc_opcode", opcode)];
            if is_test {
                fixed.push(("rd_addr", "0000"));
            } else if to_pc {
                fixed.extend([
                    ("rd_addr", PC),
                    ("set_flags", if set_flags { "1" } else { "0" }),
                ]);
                text += "pc, ";
            } else {
                registers.push(register("rd"));
                text += "$rd, ";
            }
            if group == "move" {
                fixed.push(("rn_addr", "0000"));
            } else {
                registers.push(register("rn"));
                text += "$rn, ";
            }
            let is_mov = op == "mov";
            for last in second_operands(is_mov, !(is_mov && to_pc)) {
                // A shift by a register cannot use the PC.
                if to_pc && last.isa_form == "register_shifted_register" {
                    continue;
                }
                let kind = match last.isa_form {
                    "immediate" => "imm",
                    _ => "reg",
                };
                let instruction = match (to_pc, set_flags) {
                    (true, _) => "branch_ops_dproc".into(),
                    (_, true) => format!("dproc_s1_{kind}_op2"),
                    _ => format!("{group}_s0_{kind}_op2"),
                };
                let isa_op = if to_pc { format!("{op}{s}") } else { op.into() };
                let isa_form = format!("{isa_op}_{}", last.isa_form);
                let mnemonic = format!("{}{s}", last.mnemonic.unwrap_or(op));
                let pc = if to_pc { "_PC" } else { "" };
                let name = format!("{}{}{pc}", mnemonic.to_uppercase(), last.suffix);
                let mut form = AsmForm::new(
                    name,
                    (&*instruction, &*isa_form),
                    format!("{text}{}", last.text),
                    registers.iter().cloned().chain(last.operands),
                );
                if to_pc && set_flags {
                    let effect = "copies the saved program status register (SPSR) to the CPSR";
                    form = form.side_effects(effect);
                }
                let form = fix_all(fix_all(form, &fixed), &last.fixed);
                forms.extend(with_condition(&mnemonic, form));
            }
        }
    }
    forms
}

/// Loads and stores of one register.
fn single_transfers() -> Vec<AsmForm> {
    let sign = || {
        let signs = [(0, "-".into()), (1, String::new())];
        names("sign", &["is_up_offset"], signs)
    };
    let offsets = |halfword: bool| {
        let number = |fields: &[&str]| {
            let fields = ["is_up_offset"].iter().chain(fields).copied();
            [Operand::new("offset", OperandKind::SignMagnitude, fields)]
        };
        let (by_number, by_register) = ("immediate_offset", "register_offset");
        let signed = [sign(), register("rm")];
        if halfword {
            let number = number(&["imm8_high", "imm8_low"]);
            return vec![
                LastOperand::new("_I", by_number, "$offset", number, &[]),
                LastOperand::new("_R", by_register, "$sign$rm", signed, &[]),
            ];
        }
        let shifted = signed.clone().into_iter().chain([shift(", ", true)]);
        vec![
            LastOperand::new("_I", by_number, "$offset", number(&["imm12"]), &[]),
            LastOperand::new("_R", by_register, "$sign$rm$shift", shifted, &[]),
            LastOperand::new("_RRX", by_register, "$sign$rm, rrx", signed, &RRX),
        ]
    };
    // Suffixes of the mnemonic, of our form and of the ISA's, the P and W bits,
    // and the text around the offset. `ldrt` is always post-indexed.
    let modes = [
        ("", "", "", "1", "0", "[$rn, ", "]"),
        ("", "_PRE", "_pre", "1", "1", "[$rn, ", "]!"),
        ("", "_POST", "_post", "0", "0", "[$rn], ", ""),
        ("", "_PCREL", "_pc_base", "1", "0", "[pc, ", "]"),
        ("t", "", "_post", "0", "1", "[$rn], ", ""),
    ];
    let (byte, sh) = ("is_byte_tfr", "sh_bits");
    let mut forms = vec![];
    for (mnemonic, field, value) in [
        ("ldr", byte, "0"),
        ("ldrb", byte, "1"),
        ("str", byte, "0"),
        ("strb", byte, "1"),
        ("ldrh", sh, "01"),
        ("ldrsb", sh, "10"),
        ("ldrsh", sh, "11"),
        ("strh", sh, "01"),
    ] {
        let halfword = field == sh;
        let prefix = if halfword { "hwtfr_" } else { "" };
        // Only a whole word can be loaded into the PC.
        let targets = match mnemonic {
            "ldr" => vec![
                ("load_ops".into(), false),
                ("branch_ops_data_tfr".into(), true),
            ],
            "strb" => vec![("store_byte_ops".into(), false)],
            _ if mnemonic.starts_with("ld") => vec![(format!("{prefix}load_ops"), false)],
            _ => vec![(format!("{prefix}store_ops"), false)],
        };
        for (instruction, to_pc) in &targets {
            for (t, mode, isa_mode, before, write, open, close) in modes {
                let user = t == "t";
                if user && (halfword || *to_pc) {
                    continue;
                }
                for last in offsets(halfword) {
                    let mnemonic = format!("{mnemonic}{t}");
                    let (rd, pc) = if *to_pc { ("pc", "_PC") } else { ("$rd", "") };
                    let name = format!("{}{}{mode}{pc}", mnemonic.to_uppercase(), last.suffix);
                    let isa_form = format!("{}{isa_mode}", last.isa_form);
                    let mut fixed = vec![
                        ("is_pre_idx", before),
                        ("do_writeback", write),
                        (field, value),
                    ];
                    let mut operands = vec![];
                    if *to_pc {
                        fixed.push(("rd_addr", PC));
                    } else {
                        operands.push(register("rd"));
                    }
                    if mode == "_PCREL" {
                        fixed.push(("rn_addr", PC));
                    } else {
                        operands.push(register("rn"));
                    }
                    operands.extend(last.operands);
                    let text = format!("{rd}, {open}{}{close}", last.text);
                    let mut form = AsmForm::new(name, (instruction, &*isa_form), text, operands);
                    if user {
                        let effect =
                            "accesses memory without privileges, even in a privileged mode";
                        form = form.side_effects(effect);
                    }
                    let form = fix_all(fix_all(form, &fixed), &last.fixed);
                    forms.extend(with_condition(&mnemonic, form));
                }
            }
        }
    }
    forms
}

fn block_transfers() -> Vec<AsmForm> {
    let mut forms = vec![];
    for (mnemonic, instruction, pc) in [
        ("ldm", "block_load_ops", ""),
        ("ldm", "branch_ops_block_tfr", "_PC"),
        ("stm", "block_store_ops", ""),
    ] {
        // Increment after is UAL's default.
        for (mode, before, up) in [
            ("", "0", "1"),
            ("ib", "1", "1"),
            ("da", "0", "0"),
            ("db", "1", "0"),
        ] {
            for (suffix, write, mark) in [("", "0", ""), ("_WB", "1", "!")] {
                let mnemonic = format!("{mnemonic}{mode}");
                let list = Operand::new("list", OperandKind::RegisterList, ["block_reglist"]);
                let form = AsmForm::new(
                    format!("{}{suffix}{pc}", mnemonic.to_uppercase()),
                    (instruction, "base"),
                    format!("$rn{mark}, {{$list}}"),
                    [register("rn"), list],
                )
                .fix("is_pre_idx_block", before)
                .fix("is_up_offset_block", up)
                .fix("do_writeback_block", write);
                forms.extend(with_condition(&mnemonic, form));
            }
        }
    }
    forms
}

fn multiplies() -> Vec<AsmForm> {
    let short = ("multiply_ops_mul", "base");
    let long = ("multiply_ops_mull", "base");
    let (accumulate, unsigned) = ("do_mul_accum", "is_unsigned_mul");
    let short_operands = ["rd", "rm", "rs"].map(register).to_vec();
    let mla_operands = [&*short_operands, &[register("rn")]].concat();
    // `rs` is in the field that `mul` has for `rn`.
    let rs = Operand::new("rs", OperandKind::Register, ["rn_addr"]);
    let long_operands = vec![register("rdlo"), register("rdhi"), register("rm"), rs];
    let mut forms = vec![];
    for (mnemonic, isa_form, operands, fixed) in [
        // The manual says to set the unused `rn` to zero.
        (
            "mul",
            short,
            short_operands,
            &[(accumulate, "0"), ("rn_addr", "0000")][..],
        ),
        ("mla", short, mla_operands, &[(accumulate, "1")]),
        (
            "umull",
            long,
            long_operands.clone(),
            // Despite the field's name, 0 is unsigned.
            &[(unsigned, "0"), (accumulate, "0")],
        ),
        (
            "umlal",
            long,
            long_operands.clone(),
            &[(unsigned, "0"), (accumulate, "1")],
        ),
        (
            "smull",
            long,
            long_operands.clone(),
            &[(unsigned, "1"), (accumulate, "0")],
        ),
        (
            "smlal",
            long,
            long_operands,
            &[(unsigned, "1"), (accumulate, "1")],
        ),
    ] {
        for (s, set_flags) in [("", "0"), ("s", "1")] {
            let mnemonic = format!("{mnemonic}{s}");
            let registers: Vec<_> = operands.iter().map(|o| format!("${}", o.name)).collect();
            let text = registers.join(", ");
            let name = mnemonic.to_uppercase();
            let form = AsmForm::new(name, isa_form, text, operands.clone());
            let mut form = fix_all(form.fix("set_flags", set_flags), fixed);
            // Sections 4.7.2 and 4.8.2.
            if !s.is_empty() {
                form = form.side_effects(match isa_form == long {
                    true => "sets the carry and overflow flags to meaningless values",
                    false => "sets the carry flag to a meaningless value",
                });
            }
            forms.extend(with_condition(&mnemonic, form));
        }
    }
    forms
}

fn branches_and_swaps() -> Vec<AsmForm> {
    let branch = |name: &str, link| {
        let kind = OperandKind::PcRelative { offset: 8 };
        let target = Operand::new("target", kind, ["branch_offset"]).low_zeros(2);
        AsmForm::new(name, ("branch_ops_b", "base"), "$target", [target]).fix("do_link", link)
    };
    let mut forms = vec![];
    for (encoding, cond) in CONDITIONS.iter().copied().chain([""]).enumerate() {
        let mnemonic = format!("b{cond}");
        let mut form = branch(&mnemonic.to_uppercase(), "0");
        form.text = format!("{mnemonic} {}", form.text);
        forms.push(form.fix("cond", &format!("{encoding:04b}")));
    }
    forms.extend(with_condition("bl", branch("BL", "1")));
    // A target with bit 0 set would enter Thumb state, which is not modeled. The
    // evaluator rejects it as a misaligned PC.
    let bx = AsmForm::new("BX", ("branch_ops_bx", "base"), "$rn", [register("rn")]);
    forms.extend(with_condition("bx", bx));
    for (mnemonic, byte) in [("swp", "0"), ("swpb", "1")] {
        let operands = ["rd", "rm", "rn"].map(register);
        let text = "$rd, $rm, [$rn]";
        let name = mnemonic.to_uppercase();
        let form = AsmForm::new(name, ("swap_ops", "base"), text, operands)
            .fix("is_byte_tfr", byte)
            .side_effects("locks the memory bus between the load and the store");
        forms.extend(with_condition(mnemonic, form));
    }
    forms
}

fn aliases(forms: &[AsmForm]) -> Vec<Alias> {
    // An offset of zero is left out, but not when the base is updated.
    let mut aliases: Vec<_> = forms
        .iter()
        .filter(|form| form.text.ends_with(", $offset]"))
        .map(|form| Alias {
            text: form.text.replace(", $offset]", "]"),
            target: form.name.clone(),
            operands: form
                .operands
                .iter()
                .map(|operand| match &*operand.name {
                    "offset" => AliasOperand::Value(0),
                    name => AliasOperand::Named(name.into()),
                })
                .collect(),
            preferred: true,
        })
        .collect();
    for (cond, suffix, operand) in [("", "", ""), ("${cond}", "_COND", " cond")] {
        let alias = |mnemonic: &str, text: &str, target: &str, operands: &str| {
            Alias::new(
                &format!("{mnemonic}{cond} {text}"),
                &format!("{target}{suffix}"),
                &format!("{operands}{operand}"),
            )
        };
        // LLVM prints a list of one register as `ldm` or `stmdb`.
        aliases.extend([
            alias("push", "{$list}", "STMDB_WB", "13 list+").preferred(),
            alias("pop", "{$list}", "LDM_WB", "13 list+").preferred(),
            alias("pop", "{$list}", "LDM_WB_PC", "13 list+").preferred(),
            alias("push", "{$rd}", "STR_I_PRE", "rd 13 -4"),
            alias("pop", "{$rd}", "LDR_I_POST", "rd 13 4"),
            alias("pop", "{pc}", "LDR_I_POST_PC", "13 4"),
        ]);
    }
    aliases.push(Alias::new("nop", "MOV_R", "0 0"));
    aliases
}

fn gaps() -> Vec<Gap> {
    let reason = "mul ignores Rn, and the manual says to set it to zero";
    let mut gaps = vec![
        Gap::new(("multiply_ops_mul", "base"), reason)
            .fix("do_mul_accum", "0")
            .except("rn_addr", "0000"),
    ];
    for instruction in ["hwtfr_load_ops", "hwtfr_store_ops"] {
        for form in ["immediate_offset_post", "register_offset_post"] {
            let reason = "the manual forbids the write-back bit with a post-indexed halfword, \
                          which updates the base anyway";
            let gap = Gap::new((instruction, form), reason);
            gaps.push(gap.fix("do_writeback", "1"));
        }
    }
    gaps
}

/// Syntax of [`crate::definitions::isa`].
pub fn syntax() -> Syntax {
    let forms = [
        data_processing(),
        single_transfers(),
        block_transfers(),
        multiplies(),
        branches_and_swaps(),
    ]
    .concat();
    Syntax {
        comment: "@".into(),
        immediate_prefix: "#".into(),
        aliases: aliases(&forms),
        forms,
        gaps: gaps(),
        ..Default::default()
    }
}
