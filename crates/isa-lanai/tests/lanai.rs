//! Compares the syntax table with llvm-mc, whose output
//! `scripts/syntax-fixtures.py` recorded, and the effects with a second reading
//! of the manual.
use std::{cell::Cell, collections::HashSet, sync::LazyLock};

use isa_lanai::{
    abi::abi,
    definitions::{REG_C, REG_FP, REG_N, REG_PC, REG_RCA, REG_SP, REG_V, REG_Z, flags, gpr},
    machine,
};
use isa_spec::{
    effect_analysis::analyze,
    evaluator::{EvalError, Fault, ReadState, Runner, State, StepError},
    machine::{Endianness, Machine, word_to_bits},
    semantic_matching::{BitWord, MachineState},
    syntax::{OperandNames, ResolvedSyntax},
};
use isa_testing::{check_records, check_round_trip, random_words};
use rand::{RngExt, SeedableRng, rngs::StdRng};

const LLVM: &str = include_str!("data/syntax.txt");
const NOP: u32 = 1;

static MACHINE: LazyLock<Machine> = LazyLock::new(machine);
static SYNTAX: LazyLock<ResolvedSyntax> =
    LazyLock::new(|| MACHINE.syntax.resolve(&MACHINE.isa).unwrap());

fn with_names(check: impl Fn(&OperandNames)) {
    let registers = abi().registers;
    check(&OperandNames {
        register: &|number| Some(registers.get(gpr(number as u8))?.name.clone()),
        target: &|_| unreachable!("Lanai has no PC-relative operand"),
    });
}

#[test]
fn the_machine_and_abi_are_consistent() {
    MACHINE.validate().unwrap();
    abi().validate(&MACHINE.isa).unwrap();
    LazyLock::force(&SYNTAX);
}

/// The text without hexadecimal numbers.
fn decimal(text: &str) -> String {
    let mut parts = text.split("0x");
    let first = parts.next().unwrap().to_owned();
    parts.fold(first, |done, part| {
        let end = part.find(|c: char| !c.is_ascii_hexdigit());
        let (digits, rest) = part.split_at(end.unwrap_or(part.len()));
        let number = u32::from_str_radix(digits, 16).unwrap();
        format!("{done}{number}{rest}")
    })
}

#[test]
fn encodings_and_text_match_llvm() {
    with_names(|names| {
        check_records(&SYNTAX, names, LLVM, |word, text| {
            // LLVM prints these encodings like others with the same effect. The
            // table writes them plainly, so that each text has one meaning.
            let (mnemonic, operands) = text.split_once(' ').unwrap_or((text, ""));
            let rs1 = word >> 18 & 31;
            decimal(&match (word >> 28, mnemonic) {
                (0, "mov") => format!("add %r0, {operands}"),
                (4, "mov") if word >> 16 & 1 == 1 => format!("and %r1, {operands}"),
                // This jumps to the bitwise OR, although LLVM prints `add`.
                (12, "bt") if rs1 != 0 => {
                    format!("or {}, %pc", operands.replace(" add", ","))
                }
                _ => text.to_owned(),
            })
        });
    });
}

#[test]
fn random_encodings_round_trip() {
    with_names(|names| check_round_trip(&SYNTAX, names));
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cpu {
    /// The PC is the instruction's own address.
    registers: [u32; 32],
    /// Z, N, V and C.
    flags: [bool; 4],
}

/// What one instruction does.
#[derive(Debug)]
struct Outcome {
    /// With the PC unchanged.
    cpu: Cpu,
    /// Where it jumps, and the number of delay slots.
    jump: Option<(u32, u32)>,
    /// Address and bytes.
    load: Option<(u32, u32)>,
    store: Option<(u32, Vec<u8>)>,
    /// Whether the manual leaves this undefined, so that the rest is assumed.
    undefined: bool,
    /// The flags that nobody knows afterwards. Here they have their old values.
    unknown: [bool; 4],
}

/// A state that gives flags the other value than before if nobody knows it, so that a flag
/// which just stays is noticed.
#[derive(Clone)]
struct Lanai {
    state: MachineState,
    /// Which flags the evaluator has asked for.
    unknown: Cell<[bool; 4]>,
}

impl ReadState for Lanai {
    fn read_register(&self, selector: BitWord) -> Result<BitWord, Fault> {
        self.state.read_register(selector)
    }

    fn register_width(&self, selector: BitWord) -> Result<u16, Fault> {
        self.state.register_width(selector)
    }

    fn read_byte(&self, address: u128) -> Result<u8, Fault> {
        self.state.read_byte(address)
    }

    fn check_store(&self, address: u128) -> Result<(), Fault> {
        self.state.check_store(address)
    }

    fn unknown_value(&self, selector: BitWord) -> Result<BitWord, Fault> {
        let flags = [REG_Z, REG_N, REG_V, REG_C];
        let flag = flags
            .iter()
            .position(|flag| u128::from(flag.0) == selector.value);
        let mut unknown = self.unknown.get();
        unknown[flag.ok_or(Fault::Unknown)?] = true;
        self.unknown.set(unknown);
        let old = self.read_register(selector)?;
        Ok(BitWord::new(old.value ^ 1, 1))
    }
}

impl State for Lanai {
    fn write_register(&mut self, selector: BitWord, value: BitWord) {
        self.state.write_register(selector, value);
    }

    fn write_byte(&mut self, address: u128, value: u8) {
        self.state.write_byte(address, value);
    }
}

/// The table under "Conditional Branch (BR)".
fn condition(number: u32, [z, n, v, c]: [bool; 4]) -> bool {
    match number {
        0 => true,
        1 => false,
        2 => c && !z,
        3 => !c || z,
        4 => !c,
        5 => c,
        6 => !z,
        7 => z,
        8 => !v,
        9 => v,
        10 => !n,
        11 => n,
        12 => n && v || !n && !v,
        13 => n && !v || !n && v,
        14 => n && v && !z || !n && !v && !z,
        15 => z || n && !v || !n && v,
        _ => unreachable!(),
    }
}

/// Result and flags. `C` is `None` for the logical operations, which differ
/// between RI and RR.
fn alu(op: u32, a: u32, b: u32, [z, _, _, c]: [bool; 4]) -> (u32, [Option<bool>; 4]) {
    let sum = |b: u32, carry: bool| {
        let sum = u64::from(a) + u64::from(b) + u64::from(carry);
        let result = sum as u32;
        let negative = |value: u32| value >> 31 == 1;
        let v = negative(a) == negative(b) && negative(a) != negative(result);
        (result, v, Some(sum >> 32 == 1))
    };
    let (result, v, carry) = match op {
        0 => sum(b, false),
        1 => sum(b, c),
        2 => sum(!b, true),
        3 => sum(!b, c),
        4 => (a & b, false, None),
        5 => (a | b, false, None),
        6 => (a ^ b, false, None),
        _ => unreachable!(),
    };
    let is_zero = result == 0 && (op != 3 || z);
    let flags = [Some(is_zero), Some(result >> 31 == 1), Some(v), carry];
    (result, flags)
}

/// One bit at a time. A negative amount shifts right.
fn shift(value: u32, amount: i32, arithmetic: bool) -> (u32, [Option<bool>; 4]) {
    let (mut result, mut carry) = (value, false);
    for _ in 0..amount.unsigned_abs() {
        if amount > 0 {
            carry = result >> 31 == 1;
            result <<= 1;
        } else {
            result = result >> 1 | if arithmetic { result & 1 << 31 } else { 0 };
        }
    }
    let flags = [result == 0, result >> 31 == 1, false, carry];
    (result, flags.map(Some))
}

/// The manual's instructions, read separately from the definitions. `None` for
/// what it leaves undefined or reserved.
fn execute(word: u32, before: &Cpu, memory: impl Fn(u32) -> u8) -> Option<Outcome> {
    let field = |high: u32, low: u32| word >> low & ((1 << (high - low + 1)) - 1);
    let signed = |high: u32, low: u32| {
        let unused = 31 - (high - low);
        (field(high, low) << unused) as i32 >> unused
    };
    let read = |register: u32| match register {
        0 => 0,
        1 => u32::MAX,
        _ => before.registers[register as usize],
    };
    let (rd, a, b) = (field(27, 23), read(field(22, 18)), read(field(15, 11)));
    let register_shift = |arithmetic| {
        let amount = (b >> 31 << 5 | b & 31) as i32;
        shift(a, amount << 26 >> 26, arithmetic)
    };
    // The description of `sh`, which is stricter than "RR".
    let undefined_shift = !(-31..=31).contains(&(b as i32));
    let holds = |ddd: u32| condition(ddd << 1 | field(0, 0), before.flags);

    let mut out = Outcome {
        cpu: before.clone(),
        jump: None,
        load: None,
        store: None,
        undefined: false,
        unknown: [false; 4],
    };
    let write = |out: &mut Outcome, register: u32, value: u32, slots: u32| match register {
        0 | 1 => {}
        2 => out.jump = Some((value & !3, slots)),
        _ => out.cpu.registers[register as usize] = value,
    };
    let set_flags = |out: &mut Outcome, flags: [Option<bool>; 4]| {
        for (old, new) in out.cpu.flags.iter_mut().zip(flags) {
            *old = new.unwrap_or(*old);
        }
    };

    // Loads and stores set these: the address, the updated base, the number of
    // bytes, and whether to extend with zeros and to store.
    let mut access = None;
    let (rs1, p, q) = (field(22, 18), field(17, 17) == 1, field(16, 16) == 1);
    let modes = |sum: u32, p: bool, q: bool| (if p { sum } else { a }, q.then_some(sum));
    match word >> 28 {
        opcode @ 0..=7 => {
            let half = field(15, 0);
            let (result, mut flags) = if opcode == 7 {
                let amount = signed(15, 0);
                if !(-31..=31).contains(&amount) {
                    return None;
                }
                shift(a, amount, field(16, 16) == 1)
            } else {
                let rest = if opcode == 4 { 0xffff } else { 0 };
                let constant = match field(16, 16) {
                    0 => rest << 16 | half,
                    _ => half << 16 | rest,
                };
                alu(opcode, a, constant, before.flags)
            };
            write(&mut out, rd, result, 1);
            if field(17, 17) == 1 {
                flags[3].get_or_insert(false);
                set_flags(&mut out, flags);
            }
        }
        opcode @ (8 | 9) => {
            let sum = a.wrapping_add(signed(15, 0) as u32);
            access = Some((modes(sum, p, q), 4, false, opcode == 9));
        }
        opcode @ (10 | 11) => {
            out.undefined = field(10, 8) == 7 && undefined_shift;
            let (sum, bytes) = match (field(10, 8), field(7, 3), field(2, 1)) {
                (7, 0b10000, _) => (register_shift(false).0, 4),
                (7, 0b11000, _) => (register_shift(true).0, 4),
                (7, ..) | (_, _, 3) => return None,
                (op, _, size) => (alu(op, a, b, before.flags).0, [2, 4, 1][size as usize]),
            };
            access = Some((modes(sum, p, q), bytes, field(0, 0) == 1, opcode == 11));
        }
        12 => {
            let holds = condition(field(2, 0) << 1 | field(16, 16), before.flags);
            out.undefined = field(10, 8) == 7 && field(7, 3) != 0 && undefined_shift;
            let (is_select, (result, flags)) = match (field(10, 8), field(7, 3)) {
                (7, 0) => {
                    let (result, flags) = alu(5, if holds { a } else { b }, 0, before.flags);
                    (true, (result, flags))
                }
                (7, 0b10000) => (false, register_shift(false)),
                (7, 0b11000) => (false, register_shift(true)),
                (7, _) => return None,
                (op, _) => (false, alu(op, a, b, before.flags)),
            };
            if rd == 2 && !is_select && (field(2, 0), field(16, 16)) != (0, 0) {
                return None;
            }
            if holds || is_select {
                write(&mut out, rd, result, 1);
            }
            if field(17, 17) == 1 {
                if holds || is_select {
                    set_flags(&mut out, flags);
                } else {
                    out.unknown = flags.map(|flag| flag.is_some());
                }
            }
        }
        13 => {
            let result = match field(16, 0) {
                1 => a.count_ones(),
                2 => a.leading_zeros(),
                3 => a.trailing_zeros(),
                _ => return None,
            };
            write(&mut out, rd, result, 1);
            // The manual does not say how.
            out.undefined = field(17, 17) == 1;
            if field(17, 17) == 1 {
                set_flags(&mut out, [result == 0, false, false, false].map(Some));
            }
        }
        14 => {
            let holds = holds(field(27, 25));
            if field(1, 1) == 0 {
                if holds {
                    write(&mut out, 2, field(24, 2) * 4, 1);
                }
            } else if field(24, 23) == 0b10 {
                if holds {
                    let target = a.wrapping_add((signed(17, 2) * 4) as u32);
                    write(&mut out, 2, target, 1);
                }
            } else if field(24, 23) == 0 && field(17, 2) == 0 {
                write(&mut out, rs1, holds.into(), 1);
            } else {
                return None;
            }
        }
        _ => {
            let constant = field(22, 18) << 16 | field(15, 0);
            match field(17, 15) {
                0..=3 => access = Some(((constant, None), 4, false, q)),
                4 | 5 => write(&mut out, rd, constant, 1),
                6 => {
                    let sum = a.wrapping_add(signed(9, 0) as u32);
                    let bytes = if field(14, 14) == 1 { 1 } else { 2 };
                    let address = modes(sum, field(11, 11) == 1, field(10, 10) == 1);
                    let zeros = field(12, 12) == 1;
                    access = Some((address, bytes, zeros, field(13, 13) == 1));
                }
                _ => return None,
            }
        }
    }

    if let Some(((address, new_base), bytes, zeros, is_store)) = access {
        // "Instruction Interpretation" allows no `%pc` in a store. SLS has a
        // constant in the field of Rs1, and only RRM has Rs2.
        let has_base = field(31, 28) != 15 || field(17, 15) == 6;
        let has_index = matches!(field(31, 28), 10 | 11);
        if is_store && (rd == 2 || has_base && rs1 == 2 || has_index && field(15, 11) == 2) {
            return None;
        }
        // The manual does not say which value a loaded base would get, nor which
        // one of a stored base counts, nor whether an index counts as it was
        // before the load. It does not mention an updated `%pc`.
        let loads_index = has_index && !is_store && rd == field(15, 11);
        if new_base.is_some() && (rd == rs1 || rs1 == 2 || loads_index) {
            return None;
        }
        if let Some(new_base) = new_base {
            write(&mut out, rs1, new_base, 1);
        }
        if is_store {
            let value = read(rd).to_be_bytes();
            out.store = Some((address, value[4 - bytes as usize..].to_vec()));
        } else {
            let value = (0..bytes).fold(0, |value, at| {
                value << 8 | u32::from(memory(address.wrapping_add(at)))
            });
            let unused = 32 - 8 * bytes;
            let value = match zeros {
                true => value,
                false => ((value << unused) as i32 >> unused) as u32,
            };
            // The definitions leave out a load whose result is discarded.
            out.load = (rd > 1).then_some((address, bytes));
            write(&mut out, rd, value, 2);
        }
    }
    Some(out)
}

fn set_bytes(state: &mut MachineState, address: u32, bytes: impl IntoIterator<Item = u8>) {
    for (offset, byte) in (0..).zip(bytes) {
        let address = u128::from(address.wrapping_add(offset));
        let byte = BitWord::new(byte.into(), 8);
        state.memory.insert((address, 8), byte);
    }
}

/// Every register, with a program at the PC.
fn state(cpu: &Cpu, program: &[u32]) -> MachineState {
    let mut state = MachineState::default();
    for (number, value) in (0..).zip(cpu.registers) {
        state
            .registers
            .insert(number, BitWord::new(value.into(), 32));
    }
    for (flag, value) in [REG_Z, REG_N, REG_V, REG_C].iter().zip(cpu.flags) {
        state
            .registers
            .insert(flag.0.into(), BitWord::new(value.into(), 1));
    }
    let start = cpu.registers[usize::from(REG_PC.0)];
    set_bytes(
        &mut state,
        start,
        program.iter().flat_map(|w| w.to_be_bytes()),
    );
    state
}

fn pc(state: &MachineState) -> u32 {
    state.registers[&REG_PC.0.into()].value as u32
}

/// Runs one instruction and compares the registers, flags and memory with
/// [`execute`]. Returns whether it is an instruction at all.
fn check(runner: &mut Runner, word: u32, cpu: &Cpu) -> bool {
    let start = cpu.registers[2];
    let program = [word, NOP, NOP, NOP];
    let memory = |address: u32| {
        let offset = address.wrapping_sub(start);
        match program.get(offset as usize / 4) {
            Some(word) => word.to_be_bytes()[offset as usize % 4],
            None => (address.wrapping_mul(0x9e37_79b9) >> 23) as u8,
        }
    };
    let expected = execute(word, cpu, memory);
    let mut found = Lanai {
        state: state(cpu, &program),
        unknown: Cell::default(),
    };
    let context = format!("{word:#010x} {cpu:x?}");
    let Some(expected) = expected else {
        let error = runner.step(&mut found).unwrap_err();
        assert!(
            matches!(error, StepError::Decode { .. }),
            "{error:?} {context}"
        );
        return false;
    };

    let stored = expected.store.as_ref();
    let accessed = expected
        .load
        .or(stored.map(|(address, bytes)| (*address, bytes.len() as u32)));
    if let Some((address, bytes)) = accessed {
        if stored.is_some() && address.wrapping_sub(start) < 16 {
            return true; // It would overwrite the program.
        }
        let values = (0..bytes).map(|at| memory(address.wrapping_add(at)));
        set_bytes(&mut found.state, address, values);
        if address % bytes != 0 {
            let fault = Fault::Misaligned;
            let address = address.into();
            let error = StepError::Eval(EvalError::Memory { address, fault });
            assert_eq!(runner.step(&mut found), Err(error), "{context}");
            return true;
        }
    }
    let mut wanted_memory = found.state.clone();
    if let Some((address, bytes)) = expected.store {
        set_bytes(&mut wanted_memory, address, bytes);
    }

    let mut after = expected.cpu;
    for (flag, is_unknown) in after.flags.iter_mut().zip(expected.unknown) {
        *flag ^= is_unknown;
    }
    let slots = expected.jump.map_or(0, |(_, slots)| slots);
    for step in 0..=slots {
        assert_eq!(pc(&found.state), start + 4 * step, "{context}");
        let undefined = runner.step(&mut found).expect(&context).undefined;
        let is_undefined = step == 0 && expected.undefined;
        assert_eq!(undefined.is_some(), is_undefined, "{context}");
    }
    let mut next = start + 4;
    if expected.jump.is_none() && runner.in_delay_slot() {
        // The slot of a branch that is not taken.
        assert_eq!(pc(&found.state), next, "{context}");
        runner.step(&mut found).expect(&context);
        next += 4;
    }
    after.registers[2] = expected.jump.map_or(next, |(target, _)| target);
    let wanted = MachineState {
        memory: wanted_memory.memory,
        ..state(&after, &[])
    };
    assert_eq!(found.unknown.get(), expected.unknown, "{context}");
    assert_eq!(found.state, wanted, "{context}");
    assert!(!runner.in_delay_slot(), "{context}");
    true
}

/// Registers and flags, often with limits and small or equal numbers.
fn random_cpu(rng: &mut StdRng) -> Cpu {
    let special = [
        0,
        1,
        4,
        31,
        32,
        0x7fff_ffff,
        1 << 31,
        (1 << 31) + 31,
        !0,
        !3,
        !30,
        !31,
    ];
    let mut registers = std::array::from_fn(|_| match rng.random_range(0..3) {
        0 => special[rng.random_range(0..special.len())],
        // Mostly aligned, and in no small constant's reach.
        1 => rng.random::<u32>() & !3,
        _ => rng.random(),
    });
    registers[..3].copy_from_slice(&[0, u32::MAX, 0x4000_0000]);
    Cpu {
        registers,
        flags: rng.random(),
    }
}

#[test]
fn effects_match_the_manual() {
    let mut rng = StdRng::seed_from_u64(3);
    let mut runner = Runner::new(&MACHINE).unwrap();
    random_words(&SYNTAX, 200, |_, word| {
        assert!(check(&mut runner, word as u32, &random_cpu(&mut rng)));
    });
    // These include encodings without syntax and words that are no instruction.
    let mut count = 0;
    for _ in 0..100_000 {
        count += u32::from(check(&mut runner, rng.random(), &random_cpu(&mut rng)));
    }
    assert!((50_000..99_000).contains(&count), "{count}");
}

/// Without a state that answers, nobody runs on with a flag that is not known. `select`
/// always has flags, and the logical operations never change `C`.
#[test]
fn unknown_flags_are_refused() {
    let cpu = Cpu {
        registers: std::array::from_fn(|number| 4 * number as u32),
        flags: [false; 4],
    };
    // The condition is `eq`, and `Z` is 0.
    let word = |form| encode(form, &[5, 6, 7, 7]);
    let asked = |word| {
        let mut runner = Runner::new(&MACHINE).unwrap();
        runner.step(&mut state(&cpu, &[word])).map(|_| ())
    };
    for form in ["ADDS_R_COND", "ANDS_R_COND", "SHS_R_COND"] {
        let error = asked(word(form)).unwrap_err();
        let StepError::Eval(EvalError::Register { selector, fault }) = error else {
            panic!("{form}: {error}");
        };
        let first = BitWord::new(REG_Z.0.into(), 6);
        assert_eq!((selector, fault), (first, Fault::Unknown), "{form}");
    }
    for form in ["ADD_R_COND", "AND_R_COND", "SEL"] {
        assert_eq!(asked(word(form)), Ok(()), "{form}");
    }
    // The syntax has no `select` that sets the flags.
    assert_eq!(asked(word("SEL") | 1 << 17), Ok(()));
}

/// A generator relies on what the names say.
#[test]
fn names_agree_with_effects() {
    let isa = &MACHINE.isa;
    let decoder = isa.decode_index();
    let mut conditional = HashSet::new();
    let mut conditional_with_flags = HashSet::new();
    random_words(&SYNTAX, 20, |form, word| {
        let form = &SYNTAX.forms[form].form;
        let name = form.name.as_str();
        let decoded = decoder.decode(&word_to_bits(word.into(), 32)).unwrap();
        let accesses = analyze(isa, &decoded);
        let accesses = accesses.known().unwrap();
        let (mnemonic, rest) = name.split_once('_').unwrap_or((name, ""));
        let parts: Vec<_> = rest.split('_').collect();

        let is_load = mnemonic.starts_with("LD") || mnemonic.starts_with("ULD");
        let is_store = ["ST", "STH", "STB"].contains(&mnemonic);
        // Loads into r0 and r1 are not accesses, as on RISC-V.
        let discards = is_load && word >> 23 & 31 < 2;
        let reads = !accesses.memory_reads.is_empty();
        assert_eq!(reads, is_load && !discards, "{name} {word:#x}");
        assert_eq!(
            !accesses.memory_writes.is_empty(),
            is_store,
            "{name} {word:#x}"
        );

        let possible = &accesses.registers_possibly_written;
        let sets_flags = ["RI", "R"].contains(&parts[0]) && mnemonic.ends_with('S');
        let writes_flags = flags().iter().any(|flag| possible.contains(flag));
        assert_eq!(writes_flags, sets_flags, "{name} {word:#x}");
        if sets_flags {
            // Also if its condition is false: an old flag is never alive before it. The
            // logical operations of two registers never change `C`.
            let keeps_carry = parts[0] == "R" && ["ANDS", "ORS", "XORS"].contains(&mnemonic);
            for flag in flags() {
                let is_written = flag.identifier != REG_C.0 || !keeps_carry;
                let definite = accesses.registers_definitely_written.contains(&flag);
                assert_eq!(definite, is_written, "{name} {word:#x}");
                assert_eq!(possible.contains(&flag), is_written, "{name} {word:#x}");
            }
            if parts.contains(&"COND") {
                conditional_with_flags.insert(name);
            }
        }

        let is_branch = form.instruction == "br";
        let jumps = is_branch && name != "BF" || parts.contains(&"PC");
        let names_pc = possible.contains(&gpr(REG_PC.0));
        assert!(!jumps || names_pc, "{name} {word:#x}");
        if parts.contains(&"COND") || is_branch && !["BT", "BF"].contains(&name) {
            conditional.insert(name);
            let definite = &accesses.registers_definitely_written;
            assert!(!definite.iter().any(|r| r.width == 32), "{name} {word:#x}");
        } else {
            let of_registers = |r: &&_| flags().contains(*r);
            let maybe = possible.iter().filter(|r| !of_registers(r));
            let maybe: Vec<_> = maybe.collect();
            let definite = &accesses.registers_definitely_written;
            assert!(
                maybe.iter().all(|r| definite.contains(*r)),
                "{name} {word:#x}"
            );
        }
    });
    assert_eq!(conditional.len(), 18 + 14);
    let all = [
        "ADDS", "ADDCS", "SUBS", "SUBBS", "ANDS", "ORS", "XORS", "SHS", "SHAS",
    ];
    let all = all.map(|mnemonic| format!("{mnemonic}_R_COND"));
    assert_eq!(
        conditional_with_flags,
        all.iter().map(String::as_str).collect()
    );
}

fn encode(form: &str, operands: &[i64]) -> u32 {
    let instruction = SYNTAX.instruction(form, operands).unwrap();
    SYNTAX.encode(&instruction).unwrap() as u32
}

/// `sub.f` and `subb` together subtract numbers of 64 bits, as LLVM uses them for
/// `subc` and `sube`. That only works if `subb` is `a + ~b + C`.
#[test]
fn two_subtractions_make_one_of_64_bits() {
    let mut runner = Runner::new(&MACHINE).unwrap();
    for (a, b, has_borrow) in [
        (0x7_0000_0005_u64, 0x2_0000_0003_u64, false),
        (0x7_0000_0005, 0x2_0000_0005, false),
        (0x7_0000_0005, 0x2_0000_0006, true),
        (0x1_0000_0000, 1, true),
        (0, 1, true),
        (0, 0, false),
        (0x8000_0000_0000_0000, 0xffff, true),
    ] {
        let halves = |number: u64| [number as u32, (number >> 32) as u32];
        let ([a_low, a_high], [b_low, b_high]) = (halves(a), halves(b));
        assert_eq!(a_low < b_low, has_borrow);
        let with_registers = [encode("SUBS_R", &[6, 8, 10]), encode("SUBB_R", &[7, 9, 11])];
        // Both halves of each `b` fit into 16 bits.
        let with_constants = [
            encode("SUBS_RI_LO", &[6, b_low.into(), 10]),
            encode("SUBB_RI_LO", &[7, b_high.into(), 11]),
        ];
        // The first instruction sets the carry flag, whatever it was before.
        for (program, carry) in [
            (with_registers, false),
            (with_registers, true),
            (with_constants, false),
            (with_constants, true),
        ] {
            let mut cpu = Cpu {
                registers: [0; 32],
                flags: [false, false, false, carry],
            };
            cpu.registers[2] = 0x1000;
            cpu.registers[6..10].copy_from_slice(&[a_low, a_high, b_low, b_high]);
            let mut found = state(&cpu, &program);
            for _ in program {
                runner.step(&mut found).unwrap();
            }
            let result = [10, 11].map(|number| found.registers[&number].value as u32);
            assert_eq!(result, halves(a.wrapping_sub(b)), "{a:#x} - {b:#x}");
        }
    }
}

/// The call that `LanaiAsmPrinter` writes, and the return sequence under
/// "Writing the Program Counter".
#[test]
fn a_call_returns_through_its_delay_slots() {
    let [pc_, sp, fp, rca] = [REG_PC, REG_SP, REG_FP, REG_RCA].map(|r| i64::from(r.0));
    let start = 0x1000;
    let program = [
        encode("ADD_RI_LO", &[pc_, 16, rca]),
        encode("ST_RM_PRE", &[rca, -4, sp]),
        encode("BT", &[start + 0x20]),
        encode("ADD_RI_LO", &[6, 5, 6]),   // Runs before the callee.
        encode("ADD_RI_LO", &[8, 100, 8]), // The return address.
        NOP,
        NOP,
        NOP,
        // The callee.
        encode("ST_RM_PRE", &[fp, -4, sp]),
        encode("ADD_RI_LO", &[sp, 8, fp]),
        encode("SUB_RI_LO", &[sp, 8, sp]),
        encode("ADD_R", &[6, 6, 8]),
        encode("LD_RM_PC", &[-4, fp]),
        encode("ADD_RI_LO", &[fp, 0, sp]),
        encode("LD_RM", &[-8, fp, fp]),
        encode("ADD_RI_LO", &[8, 1000, 8]), // Never runs.
    ];
    let mut cpu = Cpu {
        registers: [0; 32],
        flags: [false; 4],
    };
    cpu.registers[2] = start as u32;
    cpu.registers[sp as usize] = 0x8000;
    cpu.registers[fp as usize] = 0x1234;
    let mut found = state(&cpu, &program);
    set_bytes(&mut found, 0x7ff0, [0; 16]);
    let mut runner = Runner::new(&MACHINE).unwrap();
    for _ in 0..12 {
        runner.step(&mut found).unwrap();
    }
    let register = |number: i64| found.registers[&(number as u128)].value;
    assert_eq!(pc(&found), start as u32 + 20);
    assert_eq!(
        [register(8), register(sp), register(fp)],
        [110, 0x8000, 0x1234]
    );
}

/// LLD has no Lanai target, so this checks which operand each relocation fills.
/// The fixups that `llvm-mc` reports pair them with the same instructions.
#[test]
fn relocations_fill_the_operand() {
    let elf = abi().elf;
    let word = |form, operands: &[i64]| encode(form, operands).to_be_bytes();
    let symbol = 0x1234_8765;
    for (name, form, symbol, before, after) in [
        (
            "R_LANAI_21",
            "SLI",
            0x1b_fff7,
            &[0, 5][..],
            &[0x1b_fff7, 5][..],
        ),
        ("R_LANAI_21", "LD_SLS", 0x15_5554, &[0, 5], &[0x15_5554, 5]),
        (
            "R_LANAI_21_F",
            "ST_SLS",
            0x15_5554,
            &[5, 0],
            &[5, 0x15_5554],
        ),
        ("R_LANAI_25", "BLE", 0x1ab_cdec, &[0], &[0x1ab_cdec]),
        (
            "R_LANAI_LO16",
            "OR_RI_LO",
            symbol,
            &[5, 0, 5],
            &[5, 0x8765, 5],
        ),
        (
            "R_LANAI_HI16",
            "ADD_RI_HI",
            symbol,
            &[0, 1 << 16, 5],
            &[0, 0x1234_0000, 5],
        ),
    ] {
        let mut place = word(form, before);
        let relocation = elf.relocation(name).unwrap();
        relocation
            .apply(symbol, Endianness::Big, &mut place)
            .unwrap();
        assert_eq!(place, word(form, after), "{name}");
    }
    for (name, target) in [
        ("R_LANAI_25", 1 << 25),
        ("R_LANAI_25", 2),
        ("R_LANAI_21", 1 << 21),
        ("R_LANAI_21_F", 2),
    ] {
        let relocation = elf.relocation(name).unwrap();
        assert!(
            relocation
                .apply(target, Endianness::Big, &mut [0; 4])
                .is_err()
        );
    }
}
