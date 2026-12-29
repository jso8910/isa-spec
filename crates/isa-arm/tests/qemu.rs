//! Compares each instruction with QEMU, whose results `scripts/qemu-fixtures.sh`
//! recorded.
use isa_arm::{definitions::*, machine};
use isa_spec::syntax::AsmForm;
use isa_testing::{
    execution::{
        check_coverage, check_missing_cases_are_noticed, check_mistakes_are_noticed, check_runs,
    },
    recording::{Comparison, Recording},
};

const QEMU: &str = include_str!("data/qemu.txt");

#[test]
fn every_instruction_does_what_qemu_does() {
    check_runs(&machine(), QEMU);
}

#[test]
fn every_form_is_compared() {
    let machine = machine();
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    let with_condition = |name| [String::from(name), format!("{name}_COND")];
    let left_out: Vec<_> = NOT_COMPARED.into_iter().flat_map(with_condition).collect();
    check_coverage(&machine, &syntax, QEMU, &left_out);
}

#[test]
fn a_condition_without_both_cases_is_noticed() {
    check_missing_cases_are_noticed(&machine(), QEMU, |form| {
        // `BEQ` and the others, but not `BIC`.
        let is_branch = form.starts_with('B') && form.len() == 3 && form != "BIC";
        is_branch || form.ends_with("_COND")
    });
}

#[test]
fn a_mistake_in_the_definitions_is_noticed() {
    check_mistakes_are_noticed(&machine(), QEMU);
}

/// See [`comparison`]. Each also has a form with a condition.
const NOT_COMPARED: [&str; 13] = [
    "SUBS_I_PC",
    "SUBS_IR_PC",
    "SUBS_R_PC",
    "SUBS_RRX_PC",
    "SUBS_RSI_PC",
    "MOVS_I_PC",
    "MOVS_IR_PC",
    "MOVS_R_PC",
    "RRXS_PC",
    "LSLS_I_PC",
    "LSRS_I_PC",
    "ASRS_I_PC",
    "RORS_I_PC",
];

/// QEMU 11.2 has no ARM7TDMI. The SA-1110 is the closest that works: ARMv4, but
/// without BX. All later processors have it.
fn qemu(form: &str) -> Vec<&'static str> {
    let cpu = if form.starts_with("BX") {
        "max"
    } else {
        "sa1110"
    };
    vec!["qemu-arm", "-cpu", cpu]
}

/// The instructions that copy the SPSR to the CPSR are for processor modes that
/// have an SPSR, and QEMU's user mode has none. There it refuses moves and
/// subtractions, which return from exceptions, and the others set the flags of
/// their result. So only the address where the others land is compared.
fn comparison(form: &AsmForm, word: u32) -> Comparison {
    const MOVE: u32 = 0b1101;
    const SUBTRACT: u32 = 0b0010;
    let copies_spsr = form
        .side_effects
        .as_ref()
        .is_some_and(|e| e.contains("SPSR"));
    match copies_spsr {
        true if [MOVE, SUBTRACT].contains(&(word >> 21 & 0xf)) => Comparison::Nothing,
        true => Comparison::WithoutFlags,
        false => Comparison::Everything,
    }
}

#[test]
#[ignore = "scripts/qemu-fixtures.sh runs it to record the results"]
fn record() {
    let machine = machine();
    let recording = Recording {
        machine: &machine,
        syntax: &machine.syntax.resolve(&machine.isa).unwrap(),
        flags: &[
            (REG_N.0.into(), 31),
            (REG_Z.0.into(), 30),
            (REG_C.0.into(), 29),
            (REG_V.0.into(), 28),
        ],
        filler: 0xe7f0_00f0,
        qemu: &qemu,
        comparison: &comparison,
        special: &[],
        cases: 200,
        kept: 4,
    };
    recording.record(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/qemu.txt"));
}
