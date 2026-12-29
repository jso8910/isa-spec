//! The cycles of LLVM's model of Lanai, read again from the approved table by the
//! names of the forms.
use isa_lanai::machine;
use isa_testing::costs::{check_costs, cycles_of};

#[test]
fn every_form_costs_what_the_table_says() {
    check_costs(&machine(), |form, _| {
        let starts_with = |all: &[&str]| all.iter().any(|start| form.starts_with(start));
        match () {
            // Also those that write the PC.
            _ if starts_with(&["LD_", "ULD_", "LDH_", "ULDH_", "LDB_", "ULDB_"]) => 2,
            _ if starts_with(&["STH_", "STB_"]) => 2,
            _ => 1,
        }
    });
}

#[test]
fn a_program_costs_the_sum_of_its_instructions() {
    let machine = machine();
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    let program: &[(&str, &[i64])] = &[
        ("ADD_RI_LO", &[6, 0x100, 6]),
        ("ST_RM", &[6, 4, 6]),
        ("STH_SPLS", &[6, 4, 6]),
        ("LD_RM", &[4, 6, 7]),
        ("BT", &[0x101c]),
        ("POPC", &[6, 7]),
        ("LD_RM", &[4, 6, 7]), // Never runs.
        ("LEADZ", &[6, 7]),
    ];
    let cycles = cycles_of(&machine, &syntax, program, &[]);
    assert_eq!(cycles, [1, 1, 2, 2, 1, 1, 1]);
}
