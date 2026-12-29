//! Checks of decoding, access analysis and the machine facts that need no
//! interpreter.
use std::collections::HashSet;

use isa_arm::{
    definitions::{REG_LR, REG_PC, decode_word, isa},
    machine,
};
use isa_spec::{
    bit::Bit,
    effect_analysis::{analyze, analyze_effects},
    evaluator::Runner,
    isa_specification::{ISA, InstructionForm},
    machine::word_to_bits,
    semantic_matching::{BitWord, MachineState},
};
use rand::{RngExt, SeedableRng, rngs::StdRng};

fn bits(word: u32) -> Vec<Bit> {
    word_to_bits(word.into(), 32)
}

/// A random word which satisfies every predicate of `form` on a single field.
/// Fields that must differ can be equal. Values with all free bits equal are
/// common, to reach special shifts and registers.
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
        .flat_map(|form| vec![form; per_form])
        .map(|form| word_of(form, rng))
        .collect()
}

/// Whether a multiplication has equal registers where ARM DDI 0029E forbids it,
/// in sections 4.7.1 and 4.8.1. Written from the manual, not from the ISA.
fn has_equal_registers(word: u32) -> bool {
    let register = |low: u32| word >> low & 15;
    let (high, low, rm) = (register(16), register(12), register(0));
    match (word >> 23 & 31, word >> 4 & 15) {
        (0, 9) if word >> 22 & 1 == 0 => high == rm,
        (1, 9) => high == low || high == rm || low == rm,
        _ => false,
    }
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
    let (mut rejected, mut equal) = (0, 0);
    for word in words {
        let linear = decode_word(&isa, word);
        equal += usize::from(has_equal_registers(word));
        assert_eq!(index.decode(&bits(word)), linear, "{word:08x}");
        match linear {
            Some(decoded) => _ = reached.insert((decoded.name, decoded.form.name)),
            None => rejected += 1,
        }
    }
    let forms: usize = isa.instructions.iter().map(|i| i.forms.len()).sum();
    assert_eq!(reached.len(), forms, "every form must be exercised");
    assert!(rejected > 1_000);
    assert!(equal > 30, "only {equal} words with equal registers");

    // Queries with variable bits take a separate path through the index.
    for word in structured.iter().step_by(7) {
        let mut query = bits(*word);
        query[rng.random_range(0..32)] = Bit::Var;
        assert_eq!(index.decode(&query), isa.decode(&query), "{query:?}");
    }
}

/// Every choice of the registers that matter, for every multiplication.
#[test]
fn multiplications_need_different_registers() {
    let isa = isa();
    let index = isa.decode_index();
    let mut rng = StdRng::seed_from_u64(9);
    let mut refused = 0;
    // The bits for a long one, its signedness, accumulation and the flags.
    for operation in (0..16).filter(|operation| operation >> 2 != 1) {
        for registers in 0..1 << 12 {
            let (high, low, rm) = (registers >> 8, registers >> 4 & 15, registers & 15);
            // `mul` has zeros in place of a third operand.
            let low = if operation >> 1 == 0 { 0 } else { low };
            let rs = rng.random_range(0..15);
            let word = 0xe000_0090 | operation << 20 | high << 16 | low << 12 | rs << 8 | rm;
            let is_instruction = index.find(&bits(word)).is_some();
            assert_eq!(is_instruction, !has_equal_registers(word), "{word:08x}");
            refused += usize::from(!is_instruction);
        }
    }
    // 1 in 16 of the short ones, and 46 in 256 of the long ones.
    assert_eq!(refused, 4 * 256 + 8 * 736);
}

/// The GNU assembler warns about the same multiplications that we refuse.
#[test]
fn another_assembler_agrees_on_equal_registers() {
    let isa = isa();
    let records = include_str!("data/equal-registers.txt").lines().skip(1);
    let mut warned = 0;
    for record in records {
        let parts: Vec<_> = record.split(" | ").collect();
        let word = u32::from_str_radix(parts[0], 16).expect(record);
        let has_warning = parts[2] != "-";
        assert_eq!(decode_word(&isa, word).is_none(), has_warning, "{record}");
        warned += usize::from(has_warning);
    }
    // 9 of 27 `mul`, 27 of 81 `mla`, and 63 of 81 of each long one.
    assert_eq!(warned, 9 + 27 + 4 * 63);
}

#[test]
fn match_and_name_lookup_give_the_same_accesses() {
    let isa = isa();
    let index = isa.decode_index();
    let mut rng = StdRng::seed_from_u64(24);
    for word in structured_words(&isa, 2, &mut rng) {
        let query = bits(word);
        let Some(found) = index.find(&query) else {
            assert!(has_equal_registers(word), "{word:08x}");
            continue;
        };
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
    let machine = machine();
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
