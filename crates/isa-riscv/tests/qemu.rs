//! Compares each instruction with QEMU, whose results `scripts/qemu-fixtures.sh`
//! recorded.
use isa_riscv::machine;
use isa_testing::{
    execution::{
        check_coverage, check_missing_cases_are_noticed, check_mistakes_are_noticed, check_runs,
    },
    recording::{Comparison, Recording},
};

/// The low bits of a load into `x0`. In our definitions, it has no effect and
/// reads no memory, so it does not say which address must exist for QEMU.
const LOAD: u32 = 0b0000_0000_0011;

const QEMU: &str = include_str!("data/qemu.txt");

#[test]
fn every_instruction_does_what_qemu_does() {
    check_runs(&machine(), QEMU);
}

#[test]
fn every_form_is_compared() {
    let machine = machine();
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    check_coverage(&machine, &syntax, QEMU, &[]);
}

#[test]
fn a_branch_without_both_cases_is_noticed() {
    let branches = ["BEQ", "BNE", "BLT", "BGE", "BLTU", "BGEU"];
    check_missing_cases_are_noticed(&machine(), QEMU, |form| branches.contains(&form));
}

#[test]
fn a_mistake_in_the_definitions_is_noticed() {
    check_mistakes_are_noticed(&machine(), QEMU);
}

#[test]
#[ignore = "scripts/qemu-fixtures.sh runs it to record the results"]
fn record() {
    // `x12 = x10 / x11`, and the other divisions, by 0 and with an overflow.
    let divisions = [0x02b5_4633, 0x02b5_5633, 0x02b5_6633, 0x02b5_7633];
    let numbers = [(7, 0), (1 << 31, 0), (1 << 31, u32::MAX)];
    let special = divisions.map(|word| numbers.map(|(a, b)| (word, [(10, a), (11, b)])));
    let special = special.concat();
    let machine = machine();
    let recording = Recording {
        machine: &machine,
        syntax: &machine.syntax.resolve(&machine.isa).unwrap(),
        flags: &[],
        filler: 0xc000_1073,
        // Ibex also runs instructions at addresses that are no multiple of 4.
        qemu: &|_| vec!["qemu-riscv32", "-cpu", "lowrisc-ibex"],
        comparison: &|_, word| match word & 0xfff == LOAD {
            true => Comparison::Nothing,
            false => Comparison::Everything,
        },
        special: &special,
        cases: 200,
        kept: 20,
    };
    recording.record(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/qemu.txt"));
}
