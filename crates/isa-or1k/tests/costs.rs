//! The cycles of the OR1200, read again from the approved table by the names of the
//! forms.
use isa_or1k::machine;
use isa_testing::costs::{check_costs, cycles_of};

#[test]
fn every_form_costs_what_the_table_says() {
    check_costs(&machine(), |form, _| match form {
        "LBS" | "LBZ" | "LHS" | "LHZ" | "LWS" | "LWZ" => 2,
        "MUL" | "MULI" | "MULU" => 3,
        "DIV" | "DIVU" => 32,
        _ => 1,
    });
}

/// The delay slot counts on its own, also if it does nothing.
#[test]
fn a_program_costs_the_sum_of_its_instructions() {
    let machine = machine();
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    let program: &[(&str, &[i64])] = &[
        ("LWZ", &[3, 0x100, 0]),
        ("MULI", &[3, 3, 5]),
        ("J", &[12]),
        ("NOP", &[0]),
        ("DIVU", &[4, 3, 3]), // Never runs.
        ("SW", &[0x100, 0, 3]),
    ];
    let cycles = cycles_of(&machine, &syntax, program, &[]);
    assert_eq!(cycles, [2, 3, 1, 1, 1]);
}
