//! Checks of decoding, access analysis and the machine facts that need no
//! interpreter.
use std::collections::{BTreeMap, HashSet};

use isa_arm::{
    definitions::{REG_LR, REG_PC, decode_word, isa},
    machine,
};
use isa_spec::{
    bit::Bit,
    effect_analysis::{analyze, analyze_effects},
    evaluator::{PreparedInstruction, Runner},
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

/// Whether [`isa`] has the word's instruction and both manuals allow the word.
fn is_instruction(word: u32) -> bool {
    is_in_data_sheet(word) && is_predictable(word)
}

/// Whether the instructions of the data sheet that [`isa`] has allow this word.
/// Written from chapter 4 of ARM DDI 0029E, not from the ISA.
fn is_in_data_sheet(word: u32) -> bool {
    let bits = |low: u32, width: u32| word >> low & ((1 << width) - 1);
    let bit = |index: u32| bits(index, 1) == 1;
    let (rn, rd, rs, rm) = (bits(16, 4), bits(12, 4), bits(8, 4), bits(0, 4));
    let updates_base = !bit(24) || bit(21);
    // The reserved condition, 4.2.
    if bits(28, 4) == 15 {
        return false;
    }
    match bits(25, 3) {
        0 if bit(4) && bit(7) => match (bits(5, 2), bits(20, 5)) {
            // `mul` and `mla`, 4.7.1. Rd and Rn have changed places.
            (0, 0..=3) => rn != rm && [rn, rd, rs, rm].iter().all(|&r| r != 15),
            // Long multiplications, 4.8.1.
            (0, 8..=15) => {
                rn != rd && rn != rm && rd != rm && [rn, rd, rs, rm].iter().all(|&r| r != 15)
            }
            // `swp`, 4.12.2.
            (0, 16 | 20) => rs == 0 && [rn, rd, rm].iter().all(|&r| r != 15),
            (0, _) => false,
            // Halfwords, 4.10.3 and 4.10.5. Bit 22 says that the offset is a number.
            (sh, _) => {
                (bit(20) || sh == 1)
                    && (bit(22) || rs == 0 && rm != 15)
                    && !(updates_base && rn == 15)
            }
        },
        // Data processing. Without the S bit, a comparison is another instruction.
        class @ (0 | 1) => match (bits(21, 4), bit(20)) {
            // `bx`, 4.3.3.
            (8..=11, false) => word & 0x0fff_fff0 == 0x012f_ff10 && rm != 15,
            (operation, _) => {
                let shifts_by_register = class == 0 && bit(4);
                // 4.5.2.
                !(shifts_by_register && rs == 15)
                    && match operation {
                        8..=11 => rd == 0,
                        13 | 15 => rn == 0,
                        _ => true,
                    }
            }
        },
        2 => !(updates_base && rn == 15),
        // 4.9.4, and 4.9.5 for a base that is updated by itself after the access.
        3 => !bit(4) && !(updates_base && rn == 15) && rm != 15 && !(!bit(24) && rn == rm),
        // 4.11.1 and 4.11.5. The S bit is not supported.
        4 => !bit(22) && bits(0, 16) != 0 && rn != 15,
        5 => true,
        _ => false,
    }
}

/// Whether ARM DDI 0100I leaves the registers of this word predictable. Written
/// from its pages, not from the ISA, for words that [`is_in_data_sheet`] allows.
fn is_predictable(word: u32) -> bool {
    let bits = |low: u32, width: u32| word >> low & ((1 << width) - 1);
    let bit = |index: u32| bits(index, 1) == 1;
    let (rn, rd, rs, rm) = (bits(16, 4), bits(12, 4), bits(8, 4), bits(0, 4));
    let updates_base = !bit(24) || bit(21);
    match (bits(25, 3), bit(7), bit(4)) {
        (0, true, true) => match (bits(5, 2), bit(24)) {
            // Multiplications. The data sheet forbids more.
            (0, false) => true,
            // `swp`, A4-213 and A4-215.
            (0, true) => rn != rd && rn != rm,
            // Halfwords, A4-54 to A4-59, A4-204, A4-205, A5-38 and A5-40.
            _ => rd != 15 && !(updates_base && (rn == rd || !bit(22) && rn == rm)),
        },
        // `bx`, A4-20.
        (0, false, true) if bits(20, 5) == 0b10010 => true,
        // A shift by a register, A5-10 to A5-16.
        (0, false, true) => [rn, rd, rs, rm].iter().all(|&r| r != 15),
        // Words and bytes, A4-43 to A4-48, A4-60, A4-61, A4-193 to A4-197, A4-206,
        // A4-207, A5-25, A5-27, A5-30 and A5-32.
        (class @ (2 | 3), _, _) => {
            let (is_load, is_byte, is_user) = (bit(20), bit(22), !bit(24) && bit(21));
            // The value of a stored PC is implementation-defined, A2-9.
            !(rd == 15 && (!is_load || is_byte || is_user))
                && !(updates_base && (rn == rd || class == 3 && rn == rm))
        }
        // `stm`, A2-9 and A4-190.
        (4, _, _) => bit(20) || !bit(15),
        _ => true,
    }
}

#[test]
fn indexed_decode_matches_linear_scan() {
    let isa = isa();
    let index = isa.decode_index();
    let mut rng = StdRng::seed_from_u64(8);
    let structured = structured_words(&isa, 60, &mut rng);
    let mut words: Vec<u32> = (0..20_000).map(|_| rng.random()).collect();
    words.extend([0, u32::MAX, 0xe1a0_0000, 0xe12f_ff1e, 0xe800_0000]);
    let mut forbidden = 0;
    for &word in &structured {
        forbidden += usize::from(!is_instruction(word));
        // A single changed bit crosses between neighboring forms and gaps.
        words.extend([word, word ^ 1 << rng.random_range(0..32)]);
    }
    let mut reached = HashSet::new();
    let mut rejected = 0;
    for word in words {
        let linear = decode_word(&isa, word);
        assert_eq!(index.decode(&bits(word)), linear, "{word:08x}");
        assert_eq!(linear.is_some(), is_instruction(word), "{word:08x}");
        match linear {
            Some(decoded) => _ = reached.insert((decoded.name, decoded.form.name)),
            None => rejected += 1,
        }
    }
    let forms: usize = isa.instructions.iter().map(|i| i.forms.len()).sum();
    assert_eq!(reached.len(), forms, "every form must be exercised");
    assert!(rejected > 1_000);
    // Structured words break only conditions on two fields, such as equal registers.
    assert!(
        forbidden > 30,
        "only {forbidden} words with equal registers"
    );

    // Queries with variable bits take a separate path through the index.
    for word in structured.iter().step_by(7) {
        let mut query = bits(*word);
        query[rng.random_range(0..32)] = Bit::Var;
        assert_eq!(index.decode(&query), isa.decode(&query), "{query:?}");
    }
}

/// Every choice of three registers, for every instruction whose registers the
/// manual restricts. The fourth register and the other free bits are random.
#[test]
fn registers_are_restricted_as_in_the_manual() {
    let isa = isa();
    let index = isa.decode_index();
    let mut rng = StdRng::seed_from_u64(9);
    // A word, its other free bits, and the lowest bits of the three registers.
    for (name, word, free, registers) in [
        ("mul", 0xe000_0090, 0x0010_0f00, [16, 0, 8]),
        ("mla", 0xe020_0090, 0x0010_0f00, [16, 0, 12]),
        ("mull", 0xe080_0090, 0x0070_0f00, [16, 12, 0]),
        ("swp", 0xe100_0090, 0x0040_0000, [16, 12, 0]),
        ("ldr", 0xe600_0000, 0x01f0_0fe0, [16, 12, 0]),
        ("ldr number", 0xe400_0000, 0x01f0_0ff0, [16, 12, 0]),
        ("ldrh", 0xe000_0090, 0x01b0_0060, [16, 12, 0]),
        ("ldrh number", 0xe040_0090, 0x01b0_0f60, [16, 12, 0]),
        ("shift", 0xe000_0010, 0x01f0_0060, [16, 12, 8]),
        ("shifted", 0xe000_0010, 0x01f0_0f60, [16, 12, 0]),
        ("bx", 0xe12f_ff10, 0, [0, 0, 0]),
        ("ldm", 0xe800_0000, 0x03b0_0fff, [16, 12, 0]),
    ] {
        let mut counts = [0; 2];
        for choice in 0..1 << 12 {
            let chosen = registers
                .iter()
                .zip([choice >> 8, choice >> 4 & 15, choice & 15]);
            let chosen = chosen.fold(0, |word, (low, register)| word | register << low);
            let word = word | rng.random::<u32>() & free & !chosen | chosen;
            let expected = is_instruction(word);
            assert_eq!(
                index.find(&bits(word)).is_some(),
                expected,
                "{name} {word:08x}"
            );
            counts[usize::from(expected)] += 1;
        }
        assert!(
            counts.iter().all(|&count| count > 100),
            "{name}: {counts:?}"
        );
    }
}

/// The GNU assembler warns about the registers that we refuse, or refuses them
/// too. This lists every record where that is not so, by its messages.
#[test]
fn another_assembler_agrees_on_registers() {
    let isa = isa();
    let records = include_str!("data/registers.txt").lines().skip(1);
    let mut differences = BTreeMap::new();
    for record in records {
        let parts: Vec<_> = record.split(" | ").collect();
        let word = u32::from_str_radix(parts[0], 16).expect(record);
        if decode_word(&isa, word).is_none() == (parts[2] == "-") {
            let is_store = word >> 20 & 1 == 0;
            let stores_pc = match word >> 25 & 7 {
                2 | 3 => is_store && word >> 12 & 15 == 15,
                4 => is_store && word >> 15 & 1 == 1,
                _ => false,
            };
            let difference = if stores_pc { "stores the PC" } else { parts[2] };
            *differences.entry(difference).or_insert(0) += 1;
        }
    }
    let expected = [
        // It accepts updates of a base by itself.
        ("-", 44),
        // It accepts these, whose value is implementation-defined, and 6 of them
        // also update a base that they must not.
        ("stores the PC", 35),
        // These are undefined cases instead, see `block_transfers_of_the_base`.
        (
            "Warning: writeback of base register when in register list is UNPREDICTABLE",
            12,
        ),
        (
            "Warning: if writeback register is in list, it must be the lowest reg in the list",
            2,
        ),
    ];
    assert_eq!(differences, BTreeMap::from(expected));
}

/// Why a block transfer is undefined, with this value in every register.
fn undefined_block_transfer(isa: &ISA, word: u32, base: u32) -> Option<String> {
    let near = (-0x100..0x100).map(|distance| base.wrapping_add_signed(distance));
    let state = MachineState {
        registers: (0..20)
            .map(|r| (r, BitWord::new(base.into(), 32)))
            .collect(),
        memory: near.map(|a| ((a.into(), 8), BitWord::new(0, 8))).collect(),
        ..Default::default()
    };
    let decoded = decode_word(isa, word).expect("legal encoding");
    let prepared = PreparedInstruction::new(&decoded, isa).unwrap();
    let writes = prepared.writes(&state).unwrap();
    writes.undefined().map(str::to_owned)
}

/// ARM DDI 0100I, pages A4-37 and A4-190.
#[test]
fn block_transfers_of_the_base() {
    let isa = isa();
    let mut rng = StdRng::seed_from_u64(44);
    let undefined = |word| undefined_block_transfer(&isa, word, 0x1000);
    let mut counts = [0; 2];
    for _ in 0..10_000 {
        let base = rng.random_range(0..15);
        // Few registers below the base, so that it is often the lowest.
        let list = rng.random::<u32>() & 0xffff & rng.random::<u32>() << rng.random_range(0..16);
        let (load, update) = (rng.random::<bool>(), rng.random::<bool>());
        // `stm` cannot store the PC.
        let list = if load { list } else { list & 0x7fff };
        if list == 0 {
            continue;
        }
        let mode = rng.random_range(0..4) << 23;
        let word = 0xe800_0000 | mode | u32::from(update) << 21 | u32::from(load) << 20;
        let word = word | base << 16 | list;
        let is_listed = list >> base & 1 == 1;
        let is_lowest = list.trailing_zeros() == base;
        let expected = update && is_listed && (load || !is_lowest);
        assert_eq!(undefined(word).is_some(), expected, "{word:08x}");
        counts[usize::from(expected)] += 1;
    }
    assert!(counts.iter().all(|&count| count > 200), "{counts:?}");
    let text = "it updates the base register and also loads it";
    assert_eq!(undefined(0xe8b1_0002).as_deref(), Some(text)); // ldm r1!, {r1}
    let text = "it updates the base register and stores it, but not first";
    assert_eq!(undefined(0xe8a1_0003).as_deref(), Some(text)); // stm r1!, {r0, r1}

    // The GNU assembler warns about the same ones.
    let records = include_str!("data/registers.txt").lines().skip(1);
    for record in records.filter(|record| record.contains("{r")) {
        let word = u32::from_str_radix(&record[..8], 16).expect(record);
        if decode_word(&isa, word).is_some() {
            assert_eq!(
                undefined(word).is_none(),
                record.ends_with(" | -"),
                "{record}"
            );
        }
    }
}

/// ARM DDI 0100I, page A2-31.
#[test]
fn block_transfers_over_the_top() {
    let isa = isa();
    let mut rng = StdRng::seed_from_u64(31);
    let text = Some("it runs over the top of the address space");
    let mut counts = [0; 2];
    for _ in 0..10_000 {
        let base = 4 * rng.random_range(-20..20);
        // Without the base, whose own cases are in the test above.
        let list = rng.random_range(1..1 << 13) & rng.random::<u32>();
        if list == 0 {
            continue;
        }
        let mode = rng.random_range(0..4);
        let flags = mode << 23 | rng.random_range(0..4) << 20;
        let word = 0xe800_0000 | flags | 13 << 16 | list;
        // 4.11.3: the lowest address, without wrapping around.
        let bytes = 4 * i64::from(list.count_ones());
        let lowest = i64::from(base)
            + match mode {
                0 => 4 - bytes,
                1 => 0,
                2 => -bytes,
                _ => 4,
            };
        // Addresses below 0 are at the top of memory.
        let expected = lowest < 0 && lowest + bytes > 0;
        let reason = undefined_block_transfer(&isa, word, base as u32);
        let expected_text = if expected { text } else { None };
        assert_eq!(reason.as_deref(), expected_text, "{word:08x} {base}");
        counts[usize::from(expected)] += 1;
    }
    assert!(counts.iter().all(|&count| count > 200), "{counts:?}");
    // stm r2, {r3, r4}, and stm r2, {r3}, which ends exactly at the top.
    let undefined = |word| undefined_block_transfer(&isa, word, 0xffff_fffc);
    assert_eq!(undefined(0xe882_0018).as_deref(), text);
    assert_eq!(undefined(0xe882_0008), None);
}

#[test]
fn match_and_name_lookup_give_the_same_accesses() {
    let isa = isa();
    let index = isa.decode_index();
    let mut rng = StdRng::seed_from_u64(24);
    for word in structured_words(&isa, 2, &mut rng) {
        let query = bits(word);
        let Some(found) = index.find(&query) else {
            assert!(!is_instruction(word), "{word:08x}");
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
