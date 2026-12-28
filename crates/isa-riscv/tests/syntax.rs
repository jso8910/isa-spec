//! Compares the assembly syntax table with llvm-mc.
//!
//! `scripts/syntax-fixtures.py` recorded the reference data, one instruction
//! per line, as `WORD | INPUT | PRINTED | PRINTED WITHOUT ALIASES`.
use std::collections::HashSet;

use isa_riscv::{definitions, machine, syntax};
use isa_spec::syntax::{OperandNames, ResolvedSyntax};
use rand::{RngExt, SeedableRng, rngs::StdRng};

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
    with_syntax(|syntax, names| {
        let mut untested: HashSet<_> = (0..syntax.forms.len()).collect();
        let mut unused: HashSet<_> = syntax.aliases.iter().map(|a| &a.alias.text).collect();
        for line in LLVM.lines().filter(|line| !line.starts_with('#')) {
            let [word, input, printed, plain] = line.split(" | ").collect::<Vec<_>>()[..] else {
                panic!("malformed record: {line}");
            };
            let bits = u64::from_str_radix(word, 16).unwrap();
            let instruction = syntax.decode(bits, 32).expect(line);
            let form = &syntax.forms[instruction.form];
            untested.remove(&instruction.form);
            assert_eq!(syntax.encode(&instruction), Ok(bits), "{line}");

            let text = |tokens| syntax.format_as(tokens, &instruction, names).unwrap();
            assert_eq!(text(&form.text), plain, "{line}");
            // LLVM names this encoding after the Zicfilp extension, even when
            // the extension is off. The table covers RV32IM only.
            let printed = printed.replace("lpad ", "auipc zero, ");
            assert_eq!(syntax.format(&instruction, names).unwrap(), printed);

            // LLVM assembled the input to this word, so it must be one of our
            // spellings of the same word.
            if input != plain {
                let alias = syntax
                    .aliases_of(&instruction)
                    .find(|alias| text(&alias.text) == input)
                    .unwrap_or_else(|| panic!("no alias prints {line}"));
                unused.remove(&alias.alias.text);
            }
        }
        assert!(untested.is_empty(), "forms not covered: {untested:?}");
        assert!(unused.is_empty(), "aliases not covered: {unused:?}");
    });
}

/// Unlike the records, these words reach every form through its own patterns.
#[test]
fn random_encodings_round_trip() {
    with_syntax(|syntax, names| {
        let mut rng = StdRng::seed_from_u64(1);
        let mut texts = HashSet::new();
        for form in &syntax.forms {
            for _ in 0..200 {
                let pattern = &form.encodings[rng.random_range(0..form.encodings.len())];
                let bits = pattern.bits.iter().fold(0, |bits, bit| {
                    let set = match bit.is_concrete() {
                        true => *bit == isa_spec::bit::Bit::High,
                        false => rng.random(),
                    };
                    bits << 1 | u64::from(set)
                });
                let instruction = syntax.decode(bits, 32).unwrap();
                assert_eq!(syntax.forms[instruction.form].form.name, form.form.name);
                assert_eq!(syntax.encode(&instruction), Ok(bits));
                texts.insert((bits, syntax.format(&instruction, names).unwrap()));
            }
        }
        // One text for each word, and one word for each text.
        let words: HashSet<_> = texts.iter().map(|(bits, _)| bits).collect();
        let spellings: HashSet<_> = texts.iter().map(|(_, text)| text).collect();
        assert_eq!((words.len(), spellings.len()), (texts.len(), texts.len()));
    });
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
