//! Compares the assembly syntax table with llvm-mc, whose output
//! `scripts/syntax-fixtures.py` recorded.
use isa_riscv::{definitions, machine, syntax};
use isa_spec::syntax::{OperandNames, ResolvedSyntax};
use isa_testing::{check_records, check_round_trip};

const LLVM: &str = include_str!("data/syntax.txt");

/// Runs `check` with the whole table, including `ecall` and `ebreak`.
fn with_syntax(check: impl Fn(&ResolvedSyntax, &OperandNames)) {
    let mut isa = definitions::isa();
    isa.instructions.extend(definitions::encoding_only());
    let mut syntax = syntax::syntax();
    syntax.forms.extend(syntax::encoding_only());
    let registers = isa_riscv::abi::ilp32().registers;
    let names = OperandNames {
        register: &|number| {
            let register = definitions::gpr(number.try_into().ok()?);
            Some(registers.get(register)?.name.clone())
        },
        // Like llvm-mc, which does not know the address.
        target: &|distance| distance.to_string(),
    };
    check(&syntax.resolve(&isa).unwrap(), &names);
}

#[test]
fn the_machine_is_consistent() {
    let machine = machine();
    machine.validate().unwrap();
    machine.syntax.validate(&machine.isa).unwrap();
    // The table and the ISA must agree on ECALL and EBREAK too.
    let mut syntax = machine.syntax;
    syntax.forms.extend(syntax::encoding_only());
    let error = syntax.validate(&machine.isa).unwrap_err();
    assert_eq!(error, "ECALL: the ISA has no form ecall/base");
}

#[test]
fn encodings_and_text_match_llvm() {
    // LLVM names this encoding after the Zicfilp extension, even when the
    // extension is off. The table covers RV32IM only.
    let correct = |_, printed: &str| printed.replace("lpad ", "auipc zero, ");
    with_syntax(|syntax, names| check_records(syntax, names, LLVM, correct));
}

#[test]
fn random_encodings_round_trip() {
    with_syntax(check_round_trip);
}

#[test]
fn impossible_operands_are_rejected() {
    with_syntax(|syntax, _| {
        for (form, operands, problem) in [
            ("ADDI", &[1, 2, 2048][..], "imm 2048 is out of range"),
            ("ADDI", &[1, 2, -2049], "imm -2049 is out of range"),
            ("ADDI", &[1, 32, 0], "rs1 32 is out of range"),
            ("ADDI", &[1, 2], "3 operands expected, 2 given"),
            ("SLLI", &[1, 2, 32], "imm 32 is out of range"),
            ("LUI", &[1, -1], "imm -1 is out of range"),
            ("LUI", &[1, 1 << 20], "imm 1048576 is out of range"),
            ("BEQ", &[1, 2, 4096], "target 4096 is out of range"),
            ("BEQ", &[1, 2, 3], "target 3 is not a multiple of 2"),
            ("JAL", &[1, 1 << 20], "target 1048576 is out of range"),
            ("FENCE", &[16, 0], "pred 16 has no name"),
        ] {
            let error = syntax.instruction(form, operands).unwrap_err();
            assert_eq!(error, format!("{form}: {problem}"));
        }
        for illegal in [0, 0xffff_ffff, 1 << 32 | 0x13] {
            let error = syntax.decode(illegal, 32).unwrap_err();
            assert_eq!(error, format!("{illegal:#x} is not an instruction"));
        }
    });
}
