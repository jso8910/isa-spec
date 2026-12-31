//! Checks of [`Machine`] on toy ISAs: stored encodings, validation and stepping.
//!
//! The toy has 2-byte and 4-byte instructions. The first and last bit of each
//! give its size, so no instruction is a prefix of another in either byte order.
use isa_spec::{
    bit::{Bit, BitPattern},
    cost::{CYCLES_WIDTH, Cost, CostTable, cycles},
    evaluator::{EvalError, Fault, PreparedInstruction, Runner, Step, StepError},
    instruction_semantics::*,
    isa_specification::*,
    machine::{DecodeError, Endianness, Machine, word_to_bits},
    semantic_matching::{BitWord, MachineState},
    syntax::Syntax,
};
use rand::{RngExt, SeedableRng, rngs::StdRng};

const ORDERS: [Endianness; 2] = [Endianness::Little, Endianness::Big];
const LINK: u8 = 14;
const PC: u8 = 15;
const START: u128 = 0x100;

fn register(identifier: u8) -> ArchitecturalRegister {
    ArchitecturalRegister {
        identifier,
        identifier_width: 4,
        width: 32,
    }
}

fn read(register: u8) -> Expr {
    read_fixed_register(Register(register), 4, 32)
}

fn write(register: u8, value: Expr) -> Effect {
    Effect::write_register(fixed_register(Register(register), 4), value)
}

/// `0 opcode rd imm 0`, or `1 opcode rd imm 1` with a longer immediate.
fn instruction(name: &str, width: usize, opcode: &str, effects: Vec<Effect>) -> Instruction {
    let marker = if width == 16 { "0" } else { "1" };
    let form = InstructionForm::new("base").fields([
        InstructionField::constant(marker),
        InstructionField::constant(opcode),
        InstructionField::variable("rd", 4),
        InstructionField::variable("imm", width - 9),
        InstructionField::constant(marker),
    ]);
    effects.into_iter().fold(
        Instruction::new(name, width).form(form),
        Instruction::effect,
    )
}

/// Reads of the PC give the instruction's address plus `pc_read_offset`. `call`
/// links the address `link` bytes after its own.
fn toy(endianness: Endianness, pc_read_offset: u32, delay_slots: u8, link: u32) -> Machine {
    let rd = || read_register_field("rd", 32);
    let imm = || sign_extend(immediate_field("imm"), 32);
    let relative = |distance: u32| {
        let distance = distance.wrapping_sub(pc_read_offset);
        add(read(PC), constant(distance.into(), 32))
    };
    let target = || add(relative(0), imm());
    let isa = ISA {
        registers: (0..15).map(register).collect(),
        instructions: vec![
            instruction(
                "addi",
                16,
                "000",
                vec![Effect::write_register(
                    register_field("rd"),
                    add(rd(), imm()),
                )],
            ),
            instruction(
                "branch_nonzero",
                16,
                "001",
                vec![Effect::write_register_if(
                    not_expr(equal(rd(), constant(0, 32))),
                    fixed_register(Register(PC), 4),
                    target(),
                )],
            ),
            instruction(
                "store",
                16,
                "010",
                vec![Effect::write_memory(imm(), rd(), 32)],
            ),
            instruction(
                "load_half",
                32,
                "000",
                vec![Effect::write_register(
                    register_field("rd"),
                    zero_extend(read_memory(imm(), 16), 32),
                )],
            ),
            instruction(
                "call",
                32,
                "001",
                vec![write(LINK, relative(link)), write(PC, target())],
            ),
        ],
        sp: StackPointer {
            register: register(13),
            stack_size: 0,
            direction: StackDirection::Downwards,
        },
        pc: register(PC),
    };
    Machine {
        name: "toy1".into(),
        isa,
        data_endianness: endianness,
        instruction_endianness: endianness,
        instruction_alignment: 2,
        pc_read_offset,
        delay_slots,
        delay_slot_exceptions: vec![],
        strict_alignment: true,
        syntax: Syntax::default(),
        costs: vec![],
    }
}

/// Instruction bits from a name, `rd` and `imm`.
fn encode(machine: &Machine, (name, rd, imm): (&str, u8, i32)) -> Vec<Bit> {
    let instruction = machine.isa.instructions.iter().find(|i| i.name == name);
    let fields = &instruction.expect("known instruction").forms[0].fields;
    fields
        .iter()
        .flat_map(|field| match field.name.as_deref() {
            Some("rd") => word_to_bits(rd.into(), 4),
            Some(_) => word_to_bits(imm as u128, field.width()),
            None => field.pattern.bits.clone(),
        })
        .collect()
}

/// `program` stored at [`START`], zeroed registers and a page of data at 0.
fn load(machine: &Machine, program: &[(&str, u8, i32)]) -> MachineState {
    let mut state = MachineState::default();
    for id in 0..15 {
        state.registers.insert(id, BitWord::new(0, 32));
    }
    set_pc(&mut state, START);
    let code = program.iter().flat_map(|&instruction| {
        machine
            .instruction_endianness
            .bytes_from_bits(&encode(machine, instruction))
            .unwrap()
    });
    let data = (0..0x20).map(|address| (address, 0));
    for (address, byte) in data.chain((START..).zip(code)) {
        state
            .memory
            .insert((address, 8), BitWord::new(byte.into(), 8));
    }
    state
}

fn set_pc(state: &mut MachineState, address: u128) {
    state.registers.insert(PC.into(), BitWord::new(address, 32));
}

/// Runs until the PC reaches the end of the program or a step fails. Returns
/// the offset of each instruction from [`START`], and the error.
fn run(machine: &Machine, state: &mut MachineState) -> (Vec<u128>, Option<StepError>) {
    let end = 1 + state
        .memory
        .keys()
        .map(|(address, _)| *address)
        .max()
        .unwrap();
    let mut runner = Runner::new(machine).unwrap();
    let mut trace = Vec::new();
    while state.registers[&PC.into()].value != end {
        assert!(trace.len() < 100, "runaway program");
        match runner.step(state) {
            Ok(Step { address, .. }) => trace.push(address - START),
            Err(error) => return (trace, Some(error)),
        }
    }
    (trace, None)
}

#[test]
fn instruction_bits_convert_to_stored_bytes() {
    let word = 0x1234_5678_9abc_def0_u64;
    for bytes in [2, 3, 4, 6, 8] {
        let low = word & (u64::MAX >> (64 - 8 * bytes));
        let bits = word_to_bits(low.into(), 8 * bytes);
        assert_eq!(BitPattern::new(bits.clone()).to_int(), low.into());
        // Rust's own conversions are the reference.
        let stored = [&low.to_le_bytes()[..bytes], &low.to_be_bytes()[8 - bytes..]];
        for (order, stored) in ORDERS.into_iter().zip(stored) {
            assert_eq!(order.bytes_from_bits(&bits).unwrap(), stored);
            assert_eq!(order.bits_from_bytes(stored), bits);
        }
    }
    let error = |bits| {
        Endianness::Big
            .bytes_from_bits(&BitPattern::parse(bits).bits)
            .unwrap_err()
    };
    assert!(error("000011110000").contains("12 bits"));
    assert!(error("0000111x").contains("0000111x"));
}

#[test]
fn validation_names_the_problem() {
    for order in ORDERS {
        for slots in 0..=2 {
            assert_eq!(toy(order, 0, slots, 4).validate(), Ok(()));
        }
    }
    let rejected = |expected: &str, change: &dyn Fn(&mut Machine)| {
        let mut machine = toy(Endianness::Big, 0, 0, 4);
        change(&mut machine);
        let error = machine.validate().expect_err(expected);
        assert!(error.contains(expected), "{error:?} lacks {expected:?}");
        assert_eq!(Runner::new(&machine).unwrap_err(), error);
    };
    for name in ["", "1a", "aB", "a_b", "é"] {
        rejected("machine name", &|m| m.name = name.into());
    }
    rejected("3 delay slots", &|m| m.delay_slots = 3);
    for (expected, names, slots) in [
        ("3 delay slots", &["call"][..], 3),
        ("unknown instruction jump", &["call", "jump"], 1),
        ("duplicate delay slot exception", &["call", "call"], 1),
    ] {
        rejected(expected, &|m| {
            m.delay_slot_exceptions = names.iter().map(|&n| (n.into(), slots)).collect();
        });
    }
    for alignment in [0, 3] {
        rejected("not a power of two", &|m| {
            m.instruction_alignment = alignment
        });
    }
    rejected("2-byte instructions", &|m| m.instruction_alignment = 4);
    rejected("stack pointer", &|m| m.isa.sp.register = register(PC));
    rejected("register identifier 3", &|m| {
        m.isa.pc.identifier = 3;
        m.isa.pc.width = 16;
    });
    for (identifier_width, width) in [(3, 32), (0, 32), (4, 0)] {
        rejected("does not fit", &|m| {
            m.isa.pc.identifier_width = identifier_width;
            m.isa.pc.width = width;
        });
    }
    let costs = |expected: &str, change: &dyn Fn(&mut CostTable)| {
        rejected(expected, &|m| {
            let mut table = toy_costs();
            change(&mut table);
            m.costs = vec![table];
        });
    };
    costs("costs of test: no row for addi/base", &|t| {
        t.rows.remove(0);
    });
    costs("two rows for call", &|t| {
        *t = t.clone().row(["call"], 2);
    });
    for name in ["jump", "addi/other"] {
        costs(&format!("a row for {name}, which is not"), &|t| {
            *t = t.clone().row([name], 2);
        });
    }
    let register = || zero_extend(read(1), 64);
    // Only the arm that `rd` = 0 does not choose has the wrong width.
    let is_zero = || field_is("rd", 0, 4);
    let wrong: [(&str, Cost); 12] = [
        ("reads a register", register().into()),
        (
            "reads a register",
            Cost::from(1).varying(cycles(1), register()),
        ),
        ("reads memory", read_memory(cycles(0), 16).into()),
        (
            "reads memory",
            Cost::from(1).varying(read_memory(cycles(0), 16), cycles(1)),
        ),
        ("the field none", immediate_field("none").into()),
        ("the derived value x", derived_value("x").into()),
        ("expected 16 bits, got 8", constant(4, 8).into()),
        (
            "expected 16 bits, got 8",
            Cost::from(1).varying(cycles(1), constant(4, 8)),
        ),
        (
            "expected 16 bits, got 8",
            select(is_zero(), cycles(1), constant(4, 8)).into(),
        ),
        (
            "no 32-bit register 3 with a 5-bit",
            Cost::from(1).varying(
                extract(read_fixed_register(Register(3), 5, 32), 15, 0),
                cycles(1),
            ),
        ),
        (
            "no 16-bit register 0",
            Cost::from(1).varying(read_register_field("rd", 16), cycles(1)),
        ),
        // An addition has no condition.
        ("depends on nothing", Cost::from(1).without_effect(1)),
    ];
    for (expected, cost) in wrong {
        costs(expected, &|t| t.rows[0].1 = cost.clone());
    }
    rejected("table of costs for the processor test", &|m| {
        m.costs = vec![toy_costs(), toy_costs()]
    });
    let test_bit = || BitPattern::new(vec![Bit::Test; 4]);
    rejected("a field of instruction addi form base contains", &|m| {
        m.isa.instructions[0].forms[0].fields[2].pattern = test_bit()
    });
    rejected("instruction name addi", &|m| {
        m.isa.instructions[1].name = "addi".into()
    });
    rejected("form name in instruction addi base", &|m| {
        let form = m.isa.instructions[1].forms[0].clone();
        m.isa.instructions[0].forms.push(form);
    });
    for width in [0, 12, 72] {
        rejected(&format!("{width} bits"), &|m| {
            m.isa.instructions[0] = Instruction::new("odd", width);
        });
    }
    rejected("has 24 bits instead of 16", &|m| {
        let form = &mut m.isa.instructions[0].forms[0];
        form.fields.push(InstructionField::constant("00000000"));
    });
    let conditions = [
        ("one field named none, not 0", field_eq("none", "0")),
        ("4-bit field rd with 01", field_in("rd", ["0000", "01"])),
        ("without a value", and([field_eq("rd", "000x")])),
        ("compares bit 16", bit_eq(16, Bit::Low)),
        ("at least two fields", fields_differ(["rd"])),
        ("must differ: rd", fields_differ(["rd", "rd"])),
        ("one field named none, not 0", fields_differ(["rd", "none"])),
        ("the 4-bit field rd with", fields_differ(["rd", "imm"])),
        (
            "contains a test bit",
            Predicate::FieldIn {
                field_name: "rd".into(),
                values: vec![test_bit()],
            },
        ),
    ];
    for (expected, condition) in conditions {
        rejected(expected, &|m| {
            m.isa.instructions[0].forms[0].when = condition.clone()
        });
    }
}

/// All instructions of [`toy`], with a cost that depends on a field, on a register
/// and on the condition.
fn toy_costs() -> CostTable {
    let field = zero_extend(immediate_field("rd"), CYCLES_WIDTH);
    let low_byte = extract(read_register_field("rd", 32), 7, 0);
    CostTable::new("test")
        .row(["addi"], field)
        .row(["branch_nonzero"], Cost::from(3).without_effect(1))
        .row(["load_half", "call"], 2)
        .row(["store"], 9)
        .row(
            ["store/base"],
            Cost::from(4).varying(zero_extend(low_byte, CYCLES_WIDTH), cycles(7)),
        )
}

#[test]
fn costs_depend_on_fields_registers_and_the_condition() {
    let program = [
        ("addi", 5, 1),
        ("addi", 2, 1),
        ("store", 2, 0),
        ("branch_nonzero", 2, 2),
        ("branch_nonzero", 3, 2),
        ("load_half", 3, 0),
    ];
    let mut machine = toy(Endianness::Big, 0, 0, 4);
    let mut costs = |tables| {
        machine.costs = tables;
        let mut state = load(&machine, &program);
        let mut runner = Runner::new(&machine).unwrap();
        program.map(|_| runner.step(&mut state).unwrap().cycles)
    };
    assert_eq!(costs(vec![]), [1; 6]);
    // The register that the store reads holds 1.
    assert_eq!(costs(vec![toy_costs()]), [5, 2, 4 + 1, 3, 1, 2]);
    // The first table counts.
    let mut other = toy_costs();
    other.processor = "other".into();
    other.rows.pop(); // `store` has its other row.
    for (_, cost) in &mut other.rows {
        *cost = 6.into();
    }
    assert_eq!(costs(vec![other, toy_costs()]), [6; 6]);
}

/// Without the register, the typical number counts, and always the higher cost.
#[test]
fn a_comparison_uses_what_is_known() {
    let mut machine = toy(Endianness::Big, 0, 0, 4);
    machine.costs = vec![toy_costs()];
    let expected_on = |machine: &Machine, instruction, known: &[(u128, u128)]| {
        let bits = encode(machine, (instruction, 3, 0));
        let decoded = machine.isa.decode(&bits).unwrap();
        let prepared = PreparedInstruction::for_machine(&decoded, machine).unwrap();
        let mut state = MachineState::default();
        let known = known
            .iter()
            .map(|&(id, value)| (id, BitWord::new(value, 32)));
        state.registers.extend(known);
        prepared.expected_cycles(&state).unwrap()
    };
    let expected = |instruction, known: &[_]| expected_on(&machine, instruction, known);
    assert_eq!(expected("store", &[]), 4 + 7);
    assert_eq!(expected("store", &[(4, 1)]), 4 + 7);
    assert_eq!(expected("store", &[(3, 0x120)]), 4 + 0x20);
    assert_eq!(expected("branch_nonzero", &[(3, 0)]), 3);
    assert_eq!(expected("addi", &[]), 3);
    // The higher cost can also be the one without an effect.
    let mut other = machine.clone();
    other.costs[0].rows[1].1.without_effect = Some(5);
    assert_eq!(expected_on(&other, "branch_nonzero", &[]), 5);
}

/// The runner supplies the PC, as for effects.
#[test]
fn steps_report_undefined_cases() {
    for order in ORDERS {
        let mut machine = toy(order, 4, 0, 4);
        let at = |offset: u128| equal(read(PC), constant(START + 4 + offset, 32));
        let form = &mut machine.isa.instructions[0].forms[0];
        *form = form.clone().undefined_if(at(2), "it is the second");
        let mut state = load(&machine, &[("addi", 1, 1); 3]);
        let mut runner = Runner::new(&machine).unwrap();
        let mut step = || runner.step(&mut state).unwrap().undefined;
        let reasons = [step(), step(), step()];
        assert_eq!(reasons, [None, Some("it is the second".into()), None]);
        assert_eq!(state.registers[&1].value, 3);

        machine.isa.instructions[0].forms[0].undefined[0].reason = " ".into();
        let error = "an undefined case of instruction addi form base has no reason";
        assert_eq!(machine.validate(), Err(error.into()));
    }
}

/// A toy whose instructions are only the given forms, one each.
fn encodings(order: Endianness, forms: Vec<InstructionForm>) -> Machine {
    let mut machine = toy(order, 0, 0, 4);
    machine.instruction_alignment = 1;
    machine.isa.instructions = forms
        .into_iter()
        .enumerate()
        .map(|(i, form)| Instruction::new(format!("i{i}"), form.width()).form(form))
        .collect();
    machine
}

/// Compares the overlap check with every possible stored encoding. The second
/// byte of a 2-byte instruction is fixed, so 256 cases are complete.
#[test]
fn overlaps_match_an_exhaustive_search() {
    let mut rng = StdRng::seed_from_u64(0x0e71a9);
    let mut found = [0, 0];
    for case in 0..2_000 {
        let order = ORDERS[case % 2];
        let mut pattern = |width: usize| -> String {
            (0..width)
                .map(|_| ['0', '1', 'x', 'x', 'x'][rng.random_range(0..5)])
                .collect()
        };
        let mut forms = Vec::new();
        for form in 0..3 {
            let mut fields = vec![
                InstructionField::named("a", BitPattern::parse(&pattern(3))),
                InstructionField::named("c", BitPattern::parse(&pattern(2))),
                InstructionField::named("b", BitPattern::parse(&pattern(3))),
            ];
            let mut first_bit = 0;
            if form == 2 && case % 4 < 2 {
                // The byte stored second holds the low bits only if big-endian.
                let at = if order == Endianness::Big { 3 } else { 0 };
                fields.insert(at, c("00000000"));
                first_bit = if at == 0 { 8 } else { 0 };
            }
            let mut conditions = vec![
                field_in("b", [pattern(3), pattern(3)]),
                bit_eq(first_bit, Bit::High),
            ];
            if form > 0 {
                conditions.push(fields_differ(["a", "b"]));
            }
            let form = InstructionForm::new("f").fields(fields);
            forms.push(form.when(and(conditions)));
        }
        let machine = encodings(order, forms);
        let matches = |i: &Instruction, first: u8| {
            let stored = [first, 0];
            let bits = order.bits_from_bytes(&stored[..i.width / 8]);
            i.find_match(&bits).is_some()
        };
        let overlap = (0..=u8::MAX).any(|first| {
            let all = &machine.isa.instructions;
            all.iter().filter(|i| matches(i, first)).count() > 1
        });
        let result = machine.validate();
        assert_eq!(result.is_err(), overlap, "{result:?}\n{:#?}", machine.isa);
        found[usize::from(overlap)] += 1;
    }
    assert!(found[0] > 100 && found[1] > 100, "{found:?}");
}

#[test]
fn overlap_errors_give_a_pattern_that_matches_both() {
    let form = |name: &str, bits: &'static str| InstructionForm::new(name).field(c(bits));
    let error = |order, forms| encodings(order, forms).validate().unwrap_err();

    let same_size = || vec![form("x", "0x1x0000"), form("y", "xx100x00")];
    let message = error(Endianness::Little, same_size());
    assert!(message.contains("instruction i0 form x"), "{message}");
    assert!(message.contains("instruction i1 form y"), "{message}");
    let example = message.rsplit(' ').next().unwrap();
    for fill in ["0", "1"] {
        let bits = BitPattern::parse(&example.replace('x', fill)).bits;
        let machine = encodings(Endianness::Little, same_size());
        for instruction in &machine.isa.instructions {
            assert!(instruction.find_match(&bits).is_some(), "{message}");
        }
    }

    // Two forms of one instruction are ambiguous too.
    let mut machine = encodings(Endianness::Little, vec![form("x", "0x1x0000")]);
    machine.isa.instructions[0]
        .forms
        .push(form("y", "xx100x00"));
    assert_eq!(
        machine.validate().unwrap_err(),
        message.replace("instruction i1", "instruction i0")
    );

    // Of `xxxx0000`, only words with different fields match both.
    let fields = || ["a", "b"].map(|name| InstructionField::variable(name, 2));
    let differ = InstructionForm::new("x").fields(fields()).field(c("0000"));
    let differ = differ.when(fields_differ(["a", "b"]));
    let forms = |bits| vec![differ.clone(), form("y", bits)];
    let message = error(Endianness::Big, forms("01xx0000"));
    assert!(message.ends_with(" 011x0000"), "{message}");
    let machine = encodings(Endianness::Big, forms("01010000"));
    assert_eq!(machine.validate(), Ok(()));

    // Which bits are stored first decides whether there is a prefix.
    let prefix = || vec![form("short", "1010xxxx"), form("long", "1010000011110000")];
    let message = error(Endianness::Big, prefix());
    assert!(message.contains("8 and 16 bits"), "{message}");
    assert!(message.ends_with(" 1010000011110000"), "{message}");
    assert_eq!(encodings(Endianness::Little, prefix()).validate(), Ok(()));
    let suffix = || vec![form("short", "1111xxxx"), form("long", "1010000011110000")];
    assert!(error(Endianness::Little, suffix()).contains("8 and 16 bits"));
    assert_eq!(encodings(Endianness::Big, suffix()).validate(), Ok(()));

    // A decoder of a machine that was not validated still refuses to guess.
    let machine = encodings(Endianness::Big, prefix());
    let decoder = machine.decoder().unwrap();
    assert_eq!(decoder.decode(&[0xa1, 0xf0]).unwrap().name, "i0");
    assert_eq!(
        decoder.decode(&[0xa0, 0xf0]),
        Err(DecodeError::Ambiguous {
            first: "i0".into(),
            second: "i1".into()
        })
    );
}

/// A loop over both sizes, with loads and stores, gives the same result in both
/// byte orders and for any PC read offset.
#[test]
fn programs_run_from_memory() {
    let program = [
        ("addi", 1, 3),             // 0
        ("load_half", 2, 0x10),     // 2
        ("addi", 2, 0x21),          // 6
        ("store", 2, 0x10),         // 8
        ("addi", 1, -1),            // 10
        ("branch_nonzero", 1, -10), // 12
    ];
    for order in ORDERS {
        for offset in [0, 4, 8] {
            let machine = toy(order, offset, 0, 4);
            let mut state = load(&machine, &program);
            state.memory.insert((0x10, 8), BitWord::new(0x12, 8));
            state.memory.insert((0x11, 8), BitWord::new(0x34, 8));
            let (trace, error) = run(&machine, &mut state);
            assert_eq!(error, None);
            let body = [2, 6, 8, 10, 12];
            assert_eq!(trace, [&[0], &body[..], &body, &body].concat());
            // A big-endian word store puts the low half at 0x12, not at 0x10.
            let expected = match order {
                Endianness::Little => 0x3412 + 3 * 0x21,
                Endianness::Big => 0x21,
            };
            assert_eq!(state.registers[&2].value, expected);
        }
    }
}

/// Slots run once before a transfer takes effect, see the values that the
/// transfer wrote, and run even if the branch is not taken. The count is the
/// machine's own or one given for each instruction.
#[test]
fn delay_slots_run_before_the_target() {
    let program = [
        ("call", 0, 12),           // 0, slots at 4 and 6, to 12
        ("addi", LINK, 1),         // 4
        ("load_half", 4, 0),       // 6
        ("addi", 1, 1),            // 10
        ("branch_nonzero", 2, 12), // 12, not taken, slots at 14 and 16
        ("addi", 2, 5),            // 14
        ("load_half", 4, 0),       // 16
        ("branch_nonzero", 2, 10), // 20, to 30, slots at 22 and 24
        ("addi", 2, 5),            // 22
        ("load_half", 4, 0),       // 24
        ("addi", 1, 1),            // 28
        ("addi", 3, 1),            // 30
    ];
    // For each count: the trace, the distance from the call to its return
    // address, and what the slots leave in the link register and in register 2.
    let expected: [(&[u128], u32, u128, u128); 3] = [
        (&[0, 12, 14, 16, 20, 30], 4, 4, 5),
        (&[0, 4, 12, 14, 16, 20, 22, 30], 6, 7, 10),
        (&[0, 4, 6, 12, 14, 16, 20, 22, 24, 30], 10, 11, 10),
    ];
    for (slots, (trace, link, linked, r2)) in (0..).zip(expected) {
        for (order, offset) in ORDERS.into_iter().flat_map(|o| [(o, 0), (o, 4)]) {
            let default = toy(order, offset, slots, link);
            let mut named = toy(order, offset, (slots + 1) % 3, link);
            named.delay_slot_exceptions =
                ["call", "branch_nonzero"].map(|n| (n.into(), slots)).into();
            for machine in [default, named] {
                let mut state = load(&machine, &program);
                assert_eq!(run(&machine, &mut state), (trace.to_vec(), None));
                assert_eq!(state.registers[&LINK.into()].value, START + linked);
                assert_eq!([1, 2, 3].map(|r| state.registers[&r].value), [0, r2, 1]);
            }
        }
    }

    // Until the slots have run, the PC register holds the address of the next.
    let machine = toy(Endianness::Big, 0, 2, 10);
    let mut state = load(&machine, &program);
    let mut runner = Runner::new(&machine).unwrap();
    for (name, target, next) in [
        ("call", Some(START + 12), 4),
        ("addi", None, 6),
        ("load_half", None, 12),
    ] {
        let step = runner.step(&mut state).unwrap();
        assert_eq!(
            (step.instruction.name.as_str(), step.target),
            (name, target)
        );
        assert_eq!(state.registers[&PC.into()].value, START + next);
        assert_eq!(runner.in_delay_slot(), next != 12);
        // Another runner can go on from here.
        let transfer = runner.transfer();
        runner = Runner::new(&machine).unwrap();
        runner.set_transfer(transfer);
    }
}

/// One machine can mix counts. Only the encodings of an instruction that name
/// the PC have slots, so `addi` has two when it writes the PC and none otherwise.
#[test]
fn instructions_can_have_their_own_delay_slots() {
    let mut machine = toy(Endianness::Big, 0, 1, 4);
    machine.delay_slot_exceptions = vec![("addi".into(), 2), ("call".into(), 0)];
    let decoder = machine.decoder().unwrap();
    for (instruction, slots) in [
        (("addi", PC, 0), 2),
        (("addi", 1, 0), 0),
        (("call", 0, 0), 0),
        (("branch_nonzero", 1, 0), 1),
        (("store", 1, 0), 0),
    ] {
        let bits = encode(&machine, instruction);
        let stored = machine.instruction_endianness.bytes_from_bits(&bits);
        let decoded = decoder.decode(&stored.unwrap()).unwrap();
        let prepared = PreparedInstruction::for_machine(&decoded, &machine).unwrap();
        assert_eq!(prepared.delay_slots(), slots, "{instruction:?}");
    }
    let program = [
        ("addi", PC, 10),         // 0, to 10, slots at 2 and 4
        ("addi", 1, 1),           // 2
        ("load_half", 2, 0),      // 4
        ("addi", 1, 16),          // 8
        ("call", 0, 6),           // 10, to 16, no slot
        ("addi", 1, 16),          // 14
        ("branch_nonzero", 1, 6), // 16, to 22, slot at 18
        ("addi", 3, 1),           // 18
        ("addi", 1, 16),          // 20
        ("addi", 3, 1),           // 22
    ];
    let mut state = load(&machine, &program);
    let trace = vec![0, 2, 4, 10, 16, 18, 22];
    assert_eq!(run(&machine, &mut state), (trace, None));
    assert_eq!([1, 3].map(|r| state.registers[&r].value), [1, 2]);
}

#[test]
fn a_transfer_in_a_delay_slot_is_an_error() {
    // Neither branch is taken: the encoding alone makes it an error. That holds
    // even if the encoding rules the branch out, as a condition "never" does.
    let branch = ("branch_nonzero", 1, 4);
    for never in [false, true] {
        // The second branch is in the last slot, or just after it.
        for (slots, program) in [
            (0, vec![branch, branch]),
            (1, vec![branch, branch]),
            (1, vec![branch, ("addi", 2, 1), branch]),
            (2, vec![branch, ("addi", 2, 1), branch]),
        ] {
            let mut machine = toy(Endianness::Big, 0, slots, 6);
            if never {
                let Effect::WriteRegister { guard, .. } =
                    &mut machine.isa.instructions[1].effects[0]
                else {
                    panic!("branches write a register");
                };
                *guard = bool_const(false);
            }
            let mut state = load(&machine, &program);
            let last = program.len() - 1;
            let in_slot = last <= slots.into();
            let error = in_slot.then(|| StepError::TransferInDelaySlot {
                address: START + 2 * last as u128,
                instruction: branch.0.into(),
            });
            let ran = program.len() - usize::from(in_slot);
            let trace = (0..ran as u128).map(|i| 2 * i).collect();
            assert_eq!(run(&machine, &mut state), (trace, error));
        }
    }
}

/// A destination that depends on state hides a transfer until it runs, so its
/// slots cannot be known from the encoding.
#[test]
fn a_computed_transfer_must_not_have_delay_slots() {
    for slots in 0..=2 {
        let mut machine = toy(Endianness::Little, 0, slots, 4);
        let destination = add(extract(read(1), 3, 0), constant(PC.into(), 4));
        machine.isa.instructions[2].effects =
            vec![Effect::write_register(destination, constant(START + 4, 32))];
        let mut state = load(&machine, &[("store", 0, 0), ("addi", 1, 1)]);
        let expected = if slots == 0 {
            (vec![0], None)
        } else {
            let error = StepError::ComputedTransfer {
                address: START,
                instruction: "store".into(),
            };
            (vec![], Some(error))
        };
        assert_eq!(run(&machine, &mut state), expected);
    }
}

#[test]
fn faults_stop_before_the_state_changes() {
    let memory = |address, fault| StepError::Eval(EvalError::Memory { address, fault });
    // The program is only `[instruction]`, so nothing after it is mapped.
    let fails = |change: &dyn Fn(&mut Machine), pc, instruction, expected: StepError| {
        let mut machine = toy(Endianness::Little, 0, 0, 4);
        let before = {
            let mut state = load(&machine, &[instruction]);
            set_pc(&mut state, pc);
            state
        };
        change(&mut machine);
        let mut state = before.clone();
        let error = Runner::new(&machine).unwrap().step(&mut state).unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(state, before);
    };
    let same = |_: &mut Machine| {};
    let misaligned = |address| memory(address, Fault::Misaligned);
    fails(&same, START, ("store", 1, 6), misaligned(6));
    fails(&same, START, ("load_half", 1, 7), misaligned(7));
    fails(
        &same,
        START + 1,
        ("addi", 1, 1),
        StepError::MisalignedPc { address: START + 1 },
    );
    // Zeros are `addi`, so remove it to leave them undefined.
    fails(
        &|m| _ = m.isa.instructions.remove(0),
        0,
        ("store", 1, 0),
        StepError::Decode {
            address: 0,
            error: DecodeError::Undefined { bytes: vec![0; 4] },
        },
    );
    // Half of a 4-byte instruction is a fetch fault, not an undefined one.
    let machine = toy(Endianness::Little, 0, 0, 4);
    let mut state = load(&machine, &[("call", 0, 0)]);
    state.memory.remove(&(START + 2, 8));
    let fault = memory(START + 2, Fault::Unmapped);
    assert_eq!(run(&machine, &mut state), (vec![], Some(fault)));

    // The same accesses are allowed without the alignment rule, and a 2-byte
    // instruction may end where memory does.
    let mut machine = machine;
    machine.strict_alignment = false;
    let program = [("load_half", 1, 7), ("store", 1, 6)];
    let mut state = load(&machine, &program);
    assert_eq!(run(&machine, &mut state), (vec![0, 4], None));
}

/// Every step fetches again, so code that a program stores is what runs.
#[test]
fn stored_code_is_executed() {
    let machine = toy(Endianness::Little, 0, 0, 4);
    let step = |runner: &mut Runner, state: &mut MachineState| {
        set_pc(state, START);
        runner.step(state).unwrap();
        state.registers[&1].value
    };
    let mut runner = Runner::new(&machine).unwrap();
    let mut state = load(&machine, &[("addi", 1, 1)]);
    assert_eq!(step(&mut runner, &mut state), 1);
    state
        .memory
        .extend(load(&machine, &[("addi", 1, 16)]).memory);
    assert_eq!(step(&mut runner, &mut state), 17);
}
