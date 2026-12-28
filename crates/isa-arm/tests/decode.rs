//! Checks of decoding, access analysis and the machine facts that need no
//! interpreter.
use std::collections::HashSet;

use isa_arm::definitions::{REG_LR, REG_PC, decode_word, isa};
use isa_spec::{
    bit::Bit,
    effect_analysis::{analyze, analyze_effects},
    evaluator::Runner,
    isa_specification::{ISA, InstructionForm},
    machine::{Endianness, Machine, word_to_bits},
    semantic_matching::{BitWord, MachineState},
    syntax::Syntax,
};
use rand::{RngExt, SeedableRng, rngs::StdRng};

fn bits(word: u32) -> Vec<Bit> {
    word_to_bits(word.into(), 32)
}

/// A random encoding which satisfies every field predicate of `form`. Values
/// with all free bits equal are common, to reach special shifts and registers.
fn word_of(form: &InstructionForm, rng: &mut StdRng) -> u32 {
    let mut word = 0;
    let mut start = 0;
    for field in &form.fields {
        let name = field.name.as_deref().unwrap_or("");
        let mut choices = form.constrain_variable_bits(&field.pattern, start, name);
        // The choices come from a HashSet. Sort them so the seed alone fixes
        // the words, and the set of differences found is reproducible.
        choices.sort_by_cached_key(|choice| format!("{choice:?}"));
        let fill = rng.random_range(0..6);
        for bit in &choices[rng.random_range(0..choices.len())].bits {
            let set = match bit {
                Bit::High => true,
                Bit::Low => false,
                _ if fill < 2 => fill == 1,
                _ => rng.random(),
            };
            word = word << 1 | u32::from(set);
        }
        start += field.width();
    }
    word
}

fn structured_words(isa: &ISA, per_form: usize, rng: &mut StdRng) -> Vec<u32> {
    let forms = isa.instructions.iter().flat_map(|i| &i.forms);
    forms
        .flat_map(|form| {
            (0..per_form)
                .map(|_| word_of(form, rng))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn indexed_decode_matches_linear_scan() {
    let isa = isa();
    let index = isa.decode_index();
    let mut rng = StdRng::seed_from_u64(8);
    let structured = structured_words(&isa, 40, &mut rng);
    let mut words: Vec<u32> = (0..20_000).map(|_| rng.random()).collect();
    words.extend([0, u32::MAX, 0xe1a0_0000, 0xe12f_ff1e, 0xe800_0000]);
    for &word in &structured {
        // A single changed bit crosses between neighboring forms and gaps.
        words.extend([word, word ^ 1 << rng.random_range(0..32)]);
    }
    let mut reached = HashSet::new();
    let mut rejected = 0;
    for word in words {
        let linear = decode_word(&isa, word);
        assert_eq!(index.decode(&bits(word)), linear, "{word:08x}");
        match linear {
            Some(decoded) => _ = reached.insert((decoded.name, decoded.form.name)),
            None => rejected += 1,
        }
    }
    let forms: usize = isa.instructions.iter().map(|i| i.forms.len()).sum();
    assert_eq!(reached.len(), forms, "every form must be exercised");
    assert!(rejected > 1_000);

    // Queries with variable bits take a separate path through the index.
    for word in structured.iter().step_by(7) {
        let mut query = bits(*word);
        query[rng.random_range(0..32)] = Bit::Var;
        assert_eq!(index.decode(&query), isa.decode(&query), "{query:?}");
    }
}

#[test]
fn match_and_name_lookup_give_the_same_accesses() {
    let isa = isa();
    let index = isa.decode_index();
    let mut rng = StdRng::seed_from_u64(24);
    for word in structured_words(&isa, 2, &mut rng) {
        let query = bits(word);
        let found = index.find(&query).unwrap();
        let decoded = found.decode(&query);
        assert_eq!(
            analyze_effects(&isa, &found.instruction.effects, &decoded),
            analyze(&isa, &decoded)
        );
    }
}

/// No two of the 188 forms overlap, and PC reads give the instruction's address
/// plus 8. ARM7TDMI-S Data Sheet, ARM DDI 0084D, section 4.4.
#[test]
fn machine_is_valid_and_pc_reads_are_offset() {
    let machine = Machine {
        name: "arm7tdmi".into(),
        isa: isa(),
        data_endianness: Endianness::Little,
        instruction_endianness: Endianness::Little,
        instruction_alignment: 4,
        pc_read_offset: 8,
        delay_slots: 0,
        delay_slot_exceptions: vec![],
        strict_alignment: false,
        syntax: Syntax::default(),
    };
    let mut runner = Runner::new(&machine).unwrap();
    let mut state = MachineState::default();
    for register in &machine.isa.registers {
        let zero = BitWord::new(0, register.width.into());
        state.registers.insert(register.identifier.into(), zero);
    }
    // `bl .+0x20` at address 0, assembled and linked by LLVM 23.1.7.
    for (address, byte) in (0..).zip([0x06, 0x00, 0x00, 0xeb]) {
        state.memory.insert((address, 8), BitWord::new(byte, 8));
    }
    assert_eq!(runner.step(&mut state).unwrap().target, Some(0x20));
    assert_eq!(state.registers[&REG_PC.0.into()].value, 0x20);
    assert_eq!(state.registers[&REG_LR.0.into()].value, 4);
}
