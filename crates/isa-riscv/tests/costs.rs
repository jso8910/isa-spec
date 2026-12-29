//! The cycles of Ibex, read again from the approved table by the names of the forms.
use isa_riscv::machine;
use isa_testing::costs::{check_costs, cycles_of};

#[test]
fn every_form_costs_what_the_table_says() {
    check_costs(&machine(), |form, _| match form {
        "LB" | "LH" | "LW" | "LBU" | "LHU" | "SB" | "SH" | "SW" | "JAL" | "JALR" => 2,
        // The higher one counts.
        "BEQ" | "BNE" | "BLT" | "BGE" | "BLTU" | "BGEU" => 3,
        "MUL" => 3,
        "MULH" | "MULHU" | "MULHSU" => 4,
        "DIV" | "DIVU" | "REM" | "REMU" => 38,
        _ => 1,
    });
}

/// A loop that runs three times.
#[test]
fn a_program_costs_the_sum_of_its_instructions() {
    let machine = machine();
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    let program: &[(&str, &[i64])] = &[
        ("ADDI", &[10, 0, 3]),
        ("LW", &[11, 0x100, 0]),
        ("ADDI", &[10, 10, -1]),
        ("BNE", &[10, 0, -8]),
        ("DIVU", &[12, 10, 10]),
        ("FENCE", &[3, 3]),
    ];
    let cycles = cycles_of(&machine, &syntax, program, &[]);
    assert_eq!(cycles, [1, 2, 1, 3, 2, 1, 3, 2, 1, 1, 38, 1]);
}
