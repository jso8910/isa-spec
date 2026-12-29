//! Checks of the [costs](isa_spec::cost) of an ISA's instructions.
use isa_spec::{
    evaluator::{PreparedInstruction, Runner},
    machine::Machine,
    semantic_matching::{BitWord, MachineState},
    syntax::ResolvedSyntax,
};

use crate::random_words;

const START: u32 = 0x1000;

/// Compares what random words of every form cost if no register is known with
/// `expected`, which gets the name of the form and the word.
pub fn check_costs(machine: &Machine, expected: impl Fn(&str, u32) -> u32) {
    let syntax = machine.syntax.resolve(&machine.isa).unwrap();
    let decoder = machine.decoder().unwrap();
    let nothing_known = MachineState::default();
    random_words(&syntax, 50, |form, word| {
        let bytes = store(machine, word as u32);
        let decoded = decoder.decode(&bytes).unwrap();
        let prepared = PreparedInstruction::for_machine(&decoded, machine).unwrap();
        let name = &syntax.forms[form].form.name;
        let cycles = prepared.expected_cycles(&nothing_known).unwrap();
        assert_eq!(cycles, expected(name, word as u32), "{name} {word:08x}");
    });
}

/// The bytes of an instruction of 32 bits in memory.
fn store(machine: &Machine, word: u32) -> Vec<u8> {
    let bits = isa_spec::machine::word_to_bits(word.into(), 32);
    machine
        .instruction_endianness
        .bytes_from_bits(&bits)
        .unwrap()
}

/// Runs a program of forms with their operands, and returns what each executed
/// instruction costs. It ends where the PC leaves the program. All other registers
/// and 8 KiB of memory around it are 0.
pub fn cycles_of(
    machine: &Machine,
    syntax: &ResolvedSyntax,
    program: &[(&str, &[i64])],
    registers: &[(u32, u32)],
) -> Vec<u32> {
    let mut state = MachineState::default();
    for register in machine.isa.registers.iter().chain([&machine.isa.pc]) {
        let zero = BitWord::new(0, register.width.into());
        state.registers.insert(register.identifier.into(), zero);
    }
    for &(register, value) in registers {
        state.registers.get_mut(&register.into()).unwrap().value = value.into();
    }
    let pc = u128::from(machine.isa.pc.identifier);
    state.registers.insert(pc, BitWord::new(START.into(), 32));
    let code = program.iter().flat_map(|(form, operands)| {
        let instruction = syntax.instruction(form, operands).unwrap();
        store(machine, syntax.encode(&instruction).unwrap() as u32)
    });
    let zeros = (0..2 * START).map(|address| (address, 0));
    for (address, byte) in zeros.chain((START..).zip(code)) {
        let byte = BitWord::new(byte.into(), 8);
        state.memory.insert((address.into(), 8), byte);
    }

    let end = START + 4 * program.len() as u32;
    let mut runner = Runner::new(machine).unwrap();
    let mut cycles = vec![];
    while (START..end).contains(&(state.registers[&pc].value as u32)) {
        assert!(cycles.len() < 1000, "the program does not end");
        cycles.push(runner.step(&mut state).unwrap().cycles);
    }
    cycles
}
