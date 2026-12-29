//! The cycles of the ARM7TDMI, read again from the approved table by the names of
//! the forms.
use isa_arm::{definitions::REG_Z, machine};
use isa_spec::{
    evaluator::PreparedInstruction,
    machine::word_to_bits,
    semantic_matching::{BitWord, MachineState},
};
use isa_testing::costs::{check_costs, cycles_of};

#[test]
fn every_form_costs_what_the_table_says() {
    const SHIFTS: [&str; 8] = [
        "LSL_R", "LSR_R", "ASR_R", "ROR_R", "LSLS_R", "LSRS_R", "ASRS_R", "RORS_R",
    ];
    check_costs(&machine(), |form, word| {
        // A false condition costs 1, and the higher one counts.
        let form = form.strip_suffix("_COND").unwrap_or(form);
        let (form, writes_pc) = match form.strip_suffix("_PC") {
            Some(form) => (form, 2),
            None => (form, 0),
        };
        let registers = (word & 0xffff).count_ones();
        let starts_with = |start| form.starts_with(start);
        let cost = match form {
            // m = 2
            "MUL" | "MULS" => 1 + 2,
            "MLA" | "MLAS" | "UMULL" | "UMULLS" | "SMULL" | "SMULLS" => 1 + 3,
            "UMLAL" | "UMLALS" | "SMLAL" | "SMLALS" => 1 + 4,
            "SWP" | "SWPB" => 4,
            "BX" | "B" | "BL" => 3,
            _ if starts_with("LDM") => registers + 2,
            _ if starts_with("STM") => registers + 1,
            _ if starts_with("LDR") => 3,
            _ if starts_with("STR") => 2,
            _ if starts_with("B") && form.len() == 3 => 3,
            _ if form.ends_with("_RSR") || SHIFTS.contains(&form) => 2,
            _ => 1,
        };
        cost + writes_pc
    });
}

/// `m` in every case of the data sheet, section 4.8.3, with the numbers at its
/// limits. The last factor alone decides.
#[test]
fn the_last_factor_decides_the_cycles_of_a_multiplication() {
    let machine = machine();
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    // The factor, and `m` without and with a sign.
    for (factor, unsigned, signed) in [
        (0, 1, 1),
        (0xff, 1, 1),
        (0x100, 2, 2),
        (0xffff, 2, 2),
        (0x1_0000, 3, 3),
        (0xff_ffff, 3, 3),
        (0x100_0000, 4, 4),
        (0x7fff_ffff, 4, 4),
        (0x8000_0000, 4, 4),
        (0xfeff_ffff, 4, 4),
        (0xff00_0000, 4, 3),
        (0xfffe_ffff, 4, 3),
        (0xffff_0000, 4, 2),
        (0xffff_feff, 4, 2),
        (0xffff_ff00, 4, 1),
        (0xffff_ffff, 4, 1),
    ] {
        for (form, operands, expected) in [
            ("MUL", &[0, 1, 2][..], signed + 1),
            ("MULS", &[0, 1, 2], signed + 1),
            ("MLA", &[0, 1, 2, 3], signed + 2),
            ("UMULL", &[0, 3, 1, 2], unsigned + 2),
            ("SMULL", &[0, 3, 1, 2], signed + 2),
            ("UMLAL", &[0, 3, 1, 2], unsigned + 3),
            ("SMLAL", &[0, 3, 1, 2], signed + 3),
        ] {
            // The other factor would give another number.
            let other = if factor < 0x100 { 0x7fff_ffff } else { 0 };
            let registers = [(1, other), (2, factor)];
            let program = [(form, operands)];
            let cycles = cycles_of(&machine, &syntax, &program, &registers);
            assert_eq!(cycles, [expected], "{form} {factor:#x}");

            // A comparison that knows the factor uses it too.
            let instruction = syntax.instruction(form, operands).unwrap();
            let word = syntax.encode(&instruction).unwrap();
            let decoded = machine.isa.decode(&word_to_bits(word.into(), 32)).unwrap();
            let prepared = PreparedInstruction::for_machine(&decoded, &machine).unwrap();
            let mut known = MachineState::default();
            let factor = BitWord::new(factor.into(), 32);
            known.registers.insert(2, factor);
            assert_eq!(prepared.expected_cycles(&known), Ok(expected));
        }
    }
}

/// `eq` is condition 0, and the flag Z decides it.
#[test]
fn a_false_condition_costs_one_cycle() {
    let machine = machine();
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    let program: &[(&str, &[i64])] = &[
        ("STMDB_WB", &[13, 0b1111]),
        ("LDM_WB_COND", &[13, 0b1111, 0]),
        ("MUL_COND", &[0, 1, 2, 0]), // The factor has 17 bits.
        ("ADD_RSR", &[0, 1, 2, 0, 3]),
        ("BEQ", &[8]),
        ("SWP", &[0, 1, 4]),
        ("STR_I_COND", &[1, 4, 0, 0]),
        ("LDR_I_PC", &[4, 0]),
    ];
    let registers = [(2, 0x1_0000), (4, 0x100), (13, 0x800)];
    let run = |is_equal| {
        let registers = [&registers[..], &[(REG_Z.0.into(), is_equal)]].concat();
        cycles_of(&machine, &syntax, program, &registers)
    };
    assert_eq!(run(0), [5, 1, 1, 2, 1, 4, 1, 5]);
    // The store writes no register, but it has its effect.
    assert_eq!(run(1), [5, 6, 4, 2, 3, 2, 5]);
}
