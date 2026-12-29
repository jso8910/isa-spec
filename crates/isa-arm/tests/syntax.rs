//! Compares the assembly syntax table with llvm-mc, whose output
//! `scripts/syntax-fixtures.py` recorded, and with the ISA's effects.
use std::sync::LazyLock;

use isa_arm::{
    definitions::{flags, gpr},
    machine,
};
use isa_spec::{
    effect_analysis::analyze,
    machine::{Machine, word_to_bits},
    syntax::{OperandNames, ResolvedSyntax},
};
use isa_testing::{check_records, check_round_trip, random_words};

const LLVM: &str = include_str!("data/syntax.txt");

static MACHINE: LazyLock<Machine> = LazyLock::new(machine);
/// Checking the table takes seconds, so the tests share the result.
static SYNTAX: LazyLock<ResolvedSyntax> =
    LazyLock::new(|| MACHINE.syntax.resolve(&MACHINE.isa).unwrap());

fn with_names(check: impl Fn(&OperandNames)) {
    let registers = isa_arm::abi::aapcs32().registers;
    check(&OperandNames {
        register: &|number| Some(registers.get(gpr(number as u8))?.name.clone()),
        // Like llvm-mc, which prints the encoded offset.
        target: &|distance| format!("#{}", distance - 8),
    });
}

#[test]
fn the_machine_is_consistent() {
    MACHINE.validate().unwrap();
    assert_eq!(SYNTAX.forms.len(), 915);
    // As in llvm-mc's `@ encoding:`.
    assert_eq!(MACHINE.syntax.comment, "@");
}

#[test]
fn encodings_and_text_match_llvm() {
    with_names(|names| check_records(&SYNTAX, names, LLVM, |_, text| text.to_owned()));
}

#[test]
fn random_encodings_round_trip() {
    with_names(|names| check_round_trip(&SYNTAX, names));
}

/// A form's name says what it does, and a generator relies on the difference
/// between forms that always run and those with a condition.
#[test]
fn names_agree_with_effects() {
    let isa = &MACHINE.isa;
    let decoder = isa.decode_index();
    random_words(&SYNTAX, 5, |form, word| {
        let name = &SYNTAX.forms[form].form.name;
        let decoded = decoder.decode(&word_to_bits(word.into(), 32)).unwrap();
        let accesses = analyze(isa, &decoded);
        let accesses = accesses.known().unwrap();
        let mut parts = name.split('_');
        let mnemonic = parts.next().unwrap();
        let to_pc = parts.any(|part| part == "PC");
        let starts = |prefixes: &[&str]| prefixes.iter().any(|p| mnemonic.starts_with(p));

        let possible = &accesses.registers_possibly_written;
        let definite = &accesses.registers_definitely_written;
        let always = word >> 28 == 14;
        assert_eq!(
            always,
            !name.ends_with("_COND") && !is_conditional_branch(name)
        );
        match always {
            true => assert_eq!(possible, definite, "{name} {word:#x}"),
            false => assert!(definite.is_empty(), "{name} {word:#x}"),
        }
        let jumps = is_conditional_branch(name) || ["B", "BL", "BX"].contains(&mnemonic);
        assert_eq!(accesses.may_write_pc, to_pc || jumps, "{name} {word:#x}");
        let reads_memory = !accesses.memory_reads.is_empty();
        assert_eq!(reads_memory, starts(&["LD", "SWP"]), "{name} {word:#x}");
        let writes_memory = !accesses.memory_writes.is_empty();
        assert_eq!(writes_memory, starts(&["ST", "SWP"]), "{name} {word:#x}");

        let hidden = if to_pc && mnemonic.ends_with('S') {
            Some("SPSR")
        } else if starts(&["LDR", "STR"]) && mnemonic.ends_with('T') {
            Some("without privileges")
        } else if starts(&["UM", "SM"]) && mnemonic.ends_with('S') {
            Some("carry and overflow flags")
        } else if ["MULS", "MLAS"].contains(&mnemonic) {
            Some("carry flag to a meaningless")
        } else {
            starts(&["SWP"]).then_some("locks the memory bus")
        };
        match (&SYNTAX.forms[form].form.side_effects, hidden) {
            (Some(effect), Some(part)) => assert!(effect.contains(part), "{name}: {effect}"),
            (effect, hidden) => assert_eq!(effect.as_deref(), hidden, "{name}"),
        }

        let compares = starts(&["TST", "TEQ", "CMP", "CMN"]);
        let sets_flags = compares || mnemonic.ends_with('S') && !jumps && !to_pc;
        let writes_flags = flags().iter().any(|flag| possible.contains(flag));
        assert_eq!(writes_flags, sets_flags, "{name} {word:#x}");
        // Setting the carry flag to itself, as `ands r0, r1, r2` does, reads it.
        if always && !sets_flags {
            let reads_flags = flags().iter().any(|f| accesses.registers_read.contains(f));
            let uses_carry = starts(&["ADC", "SBC", "RSC"]) || name.contains("RRX");
            assert_eq!(uses_carry, reads_flags, "{name} {word:#x}");
        }
    });
}

/// `BEQ` to `BLE`, which are forms of their own.
fn is_conditional_branch(name: &str) -> bool {
    name.len() == 3 && name.starts_with('B') && name != "BIC"
}

#[test]
fn impossible_operands_are_rejected() {
    for (form, operands, problem) in [
        (
            "ADD_I",
            &[1, 2, 257][..],
            "imm 257 is not a rotated immediate",
        ),
        // Only a PC destination has unsigned numbers, as in LLVM.
        (
            "MOV_I",
            &[1, 0xff00_0000],
            "imm 4278190080 is not a rotated immediate",
        ),
        (
            "MOV_I_PC",
            &[-1 << 24],
            "imm -16777216 is not a rotated immediate",
        ),
        (
            "ADD_IR",
            &[1, 2, 4],
            "imm 4 has no larger rotation than it needs",
        ),
        ("LSL_I", &[1, 2, 0], "amount 0 has no name"),
        ("ADD_RSI", &[1, 2, 3, 0], "shift 0 has no name"),
        ("ADD_R_COND", &[1, 2, 3, 14], "cond 14 has no name"),
        ("LDR_I", &[1, 2, 4096], "offset 4096 is out of range"),
        ("LDRH_I", &[1, 2, -256], "offset -256 is out of range"),
        ("LDR_I", &[15, 2, 0], "rd cannot be register 15"),
        ("MUL", &[1, 1, 2], "rd and rm must be different registers"),
        (
            "MLAS_COND",
            &[3, 3, 2, 1, 0],
            "rd and rm must be different registers",
        ),
        (
            "UMULL",
            &[1, 1, 2, 3],
            "rdlo and rdhi must be different registers",
        ),
        (
            "SMLAL",
            &[1, 2, 1, 3],
            "rdlo and rm must be different registers",
        ),
        (
            "UMULLS",
            &[1, 2, 2, 3],
            "rdhi and rm must be different registers",
        ),
        // The PC in a multiplication, as an amount of a shift and in `bx`.
        ("MUL", &[15, 1, 2], "rd cannot be register 15"),
        ("SMLAL", &[1, 2, 3, 15], "rs cannot be register 15"),
        ("LSL_R", &[0, 1, 15], "rs cannot be register 15"),
        ("BX", &[15], "rn cannot be register 15"),
        (
            "LDR_R_POST",
            &[0, 1, 1, 1, 0],
            "rn and rm must be different registers",
        ),
        // Forbidden by ARM DDI 0100I only.
        (
            "STRH_R_PRE",
            &[0, 1, 1, 1],
            "rn and rm must be different registers",
        ),
        (
            "LDRB_I_POST",
            &[1, 1, 4],
            "rd and rn must be different registers",
        ),
        ("SWP", &[1, 2, 1], "rd and rn must be different registers"),
        ("STRB_I", &[15, 1, 0], "rd cannot be register 15"),
        ("ADD_RSR", &[0, 15, 1, 0, 2], "rn cannot be register 15"),
        ("LDM", &[1, 0], "the ISA does not allow 0xe8910000"),
        ("B", &[6], "target 6 is not 8 plus a multiple of 4"),
        ("B", &[(1 << 25) + 8], "target 33554440 is out of range"),
    ] {
        let error = SYNTAX.instruction(form, operands).unwrap_err();
        assert_eq!(error, format!("{form}: {problem}"));
    }
}

#[test]
fn unsupported_words_are_rejected() {
    let unsupported = "is not an instruction";
    for (word, problem) in [
        (0xef00_0000, unsupported), // swi #0
        (0xe10f_0000, unsupported), // mrs r0, cpsr
        (0xe129_f000, unsupported), // msr cpsr_fc, r0
        (0xe8d0_0002, unsupported), // ldm r0, {r1} ^
        (0xee00_0000, unsupported), // cdp
        (0xf080_0000, unsupported), // The reserved condition.
        (0xe001_0291, unsupported), // mul r1, r1, r2
        (0xe021_0291, unsupported), // mla r1, r1, r2, r0
        (0xe081_1392, unsupported), // umull r1, r1, r2, r3
        (0xe082_1391, unsupported), // umull r1, r2, r1, r3
        (0xe0c2_1392, unsupported), // smull r1, r2, r2, r3
        (0xe5d1_f000, unsupported), // ldrb pc, [r1]
        (0xe1d1_f0b0, unsupported), // ldrh pc, [r1]
        (0xe4b1_f000, unsupported), // ldrt pc, [r1]
        (0xe1a0_f211, unsupported), // lsl pc, r1, r2
        (0xe581_f000, unsupported), // str pc, [r1]
        (0xe4a1_f000, unsupported), // strt pc, [r1]
        (0xe92d_8000, unsupported), // stmdb sp!, {pc}
        // `mul` with a register in the unused field, then `ldrh` with the
        // write-back bit after a post-indexed access.
        (
            0xe000_1291,
            "(multiply_ops_mul/base) has no assembly syntax",
        ),
        (
            0xe0f1_00b4,
            "(hwtfr_load_ops/immediate_offset_post) has no assembly syntax",
        ),
    ] {
        let error = SYNTAX.decode(word, 32).unwrap_err();
        assert_eq!(error, format!("{word:#x} {problem}"));
    }
}
