//! Checks of [`Machine`] on toy ISAs: stored encodings, validation and stepping.
//!
//! The toy has 2-byte and 4-byte instructions. The first and last bit of each
//! give its size, so no instruction is a prefix of another in either byte order.
use isa_spec::{
    bit::{Bit, BitPattern},
    evaluator::{EvalError, Fault, Runner, Step, StepError},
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
        strict_alignment: true,
        syntax: Syntax::default(),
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
        assert_eq!(toy(order, 0, 1, 4).validate(), Ok(()));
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
    rejected("2 delay slots", &|m| m.delay_slots = 2);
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
                InstructionField::named("b", BitPattern::parse(&pattern(5))),
            ];
            let mut first_bit = 0;
            if form == 2 && case % 4 < 2 {
                // The byte stored second holds the low bits only if big-endian.
                let at = if order == Endianness::Big { 2 } else { 0 };
                fields.insert(at, c("00000000"));
                first_bit = if at == 0 { 8 } else { 0 };
            }
            forms.push(InstructionForm::new("f").fields(fields).when(and([
                field_in("b", [pattern(5), pattern(5)]),
                bit_eq(first_bit, Bit::High),
            ])));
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

/// The slot runs once before a transfer takes effect, sees the values that the
/// transfer wrote, and runs even if the branch is not taken.
#[test]
fn one_delay_slot_runs_before_the_target() {
    let program = [
        ("call", 0, 10),          // 0, slot at 4, link 6, to 10
        ("addi", LINK, 1),        // 4
        ("addi", 1, 1),           // 6
        ("addi", 1, 1),           // 8
        ("branch_nonzero", 2, 6), // 10, not taken
        ("addi", 2, 5),           // 12
        ("branch_nonzero", 2, 6), // 14, to 20
        ("addi", 2, 5),           // 16
        ("addi", 1, 1),           // 18
        ("addi", 3, 1),           // 20
    ];
    for order in ORDERS {
        for offset in [0, 4] {
            let machine = toy(order, offset, 1, 6);
            let mut state = load(&machine, &program);
            assert_eq!(
                run(&machine, &mut state),
                (vec![0, 4, 10, 12, 14, 16, 20], None)
            );
            assert_eq!(state.registers[&LINK.into()].value, START + 7);
            assert_eq!([1, 2, 3].map(|r| state.registers[&r].value), [0, 10, 1]);

            let machine = toy(order, offset, 0, 4);
            let mut state = load(&machine, &program);
            assert_eq!(run(&machine, &mut state).0, [0, 10, 12, 14, 20]);
            assert_eq!(state.registers[&LINK.into()].value, START + 4);
        }
    }

    // Between the two steps, the PC register holds the address of the slot.
    let machine = toy(Endianness::Big, 0, 1, 6);
    let mut state = load(&machine, &program);
    let mut runner = Runner::new(&machine).unwrap();
    let step = runner.step(&mut state).unwrap();
    assert_eq!(step.instruction.name, "call");
    assert_eq!(step.target, Some(START + 10));
    assert!(runner.in_delay_slot());
    assert_eq!(state.registers[&PC.into()].value, START + 4);
    assert_eq!(runner.step(&mut state).unwrap().target, None);
    assert!(!runner.in_delay_slot());
    assert_eq!(state.registers[&PC.into()].value, START + 10);
}

#[test]
fn a_transfer_in_a_delay_slot_is_an_error() {
    // Neither branch is taken: the encoding alone makes it an error. That holds
    // even if the encoding rules the branch out, as a condition "never" does.
    let program = [("branch_nonzero", 1, 4), ("branch_nonzero", 1, 4)];
    for never in [false, true] {
        let with_slots = |delay_slots| {
            let mut machine = toy(Endianness::Big, 0, delay_slots, 6);
            if never {
                let Effect::WriteRegister { guard, .. } =
                    &mut machine.isa.instructions[1].effects[0]
                else {
                    panic!("branches write a register");
                };
                *guard = bool_const(false);
            }
            machine
        };
        let machine = with_slots(1);
        let mut state = load(&machine, &program);
        let error = StepError::TransferInDelaySlot {
            address: START + 2,
            instruction: "branch_nonzero".into(),
        };
        assert_eq!(run(&machine, &mut state), (vec![0], Some(error)));
        assert_eq!(state.registers[&PC.into()].value, START + 2);

        let machine = with_slots(0);
        let mut state = load(&machine, &program);
        assert_eq!(run(&machine, &mut state), (vec![0, 2], None));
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
