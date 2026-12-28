//! Standalone checks of the RV32IM specification.
//!
//! LLVM supplies the encodings. The expected results are written here from
//! the Unprivileged ISA manual, independently of the specification's effects.
use std::time::Duration;

use isa_riscv::definitions::{REG_PC, decode_word, gpr, isa};
use isa_spec::{
    decoded_program::Program,
    evaluator::{EvalError, Fault, Runner, StepError},
    machine::Machine,
    semantic_matching::{BitWord, Equivalence, MachineState, Z3EquivalenceManager},
};
use rand::{RngExt, SeedableRng, rngs::StdRng};

/// From `llvm-mc -triple=riscv32 -mattr=+m -M no-aliases`, LLVM 23.1.7. The
/// destination is x5 (x1 for jal and jalr) and the sources are x6 and x7.
const WORDS: [(&str, u32); 47] = [
    ("lui", 0x1234_52b7),
    ("auipc", 0x1234_5297),
    ("jal", 0x0010_00ef),
    ("jalr", 0xffc3_00e7),
    ("beq", 0xfe73_0ce3),
    ("bne", 0x0073_1863),
    ("blt", 0x0073_4863),
    ("bge", 0x0073_5863),
    ("bltu", 0x0073_6863),
    ("bgeu", 0x0073_7863),
    ("lb", 0xfff3_0283),
    ("lh", 0x0023_1283),
    ("lw", 0x0043_2283),
    ("lbu", 0x0013_4283),
    ("lhu", 0x0023_5283),
    ("sb", 0xfe73_0fa3),
    ("sh", 0x0073_1123),
    ("sw", 0x0073_2223),
    ("addi", 0xffb3_0293),
    ("slti", 0xffb3_2293),
    ("sltiu", 0xffb3_3293),
    ("xori", 0xffb3_4293),
    ("ori", 0xffb3_6293),
    ("andi", 0xffb3_7293),
    ("slli", 0x0073_1293),
    ("srli", 0x0073_5293),
    ("srai", 0x4073_5293),
    ("add", 0x0073_02b3),
    ("sub", 0x4073_02b3),
    ("sll", 0x0073_12b3),
    ("slt", 0x0073_22b3),
    ("sltu", 0x0073_32b3),
    ("xor", 0x0073_42b3),
    ("srl", 0x0073_52b3),
    ("sra", 0x4073_52b3),
    ("or", 0x0073_62b3),
    ("and", 0x0073_72b3),
    ("fence", 0x0330_000f),
    ("fence_tso", 0x8330_000f),
    ("mul", 0x0273_02b3),
    ("mulh", 0x0273_12b3),
    ("mulhsu", 0x0273_22b3),
    ("mulhu", 0x0273_32b3),
    ("div", 0x0273_42b3),
    ("divu", 0x0273_52b3),
    ("rem", 0x0273_62b3),
    ("remu", 0x0273_72b3),
];

const PC: u32 = 0x8000_0100;

fn load(state: &MachineState, address: u32, bytes: u32) -> u32 {
    (0..bytes).fold(0, |value, i| {
        let byte = state.memory[&(u128::from(address.wrapping_add(i)), 8)].value as u32;
        value | byte << (8 * i)
    })
}

/// State after `name` runs on `state`, with x6 = `a` and x7 = `b`.
fn expected(name: &str, state: &MachineState, a: u32, b: u32) -> MachineState {
    let (sa, sb) = (a as i32, b as i32);
    let (wa, wb) = (i64::from(sa), i64::from(sb));
    let imm = -5_i32;
    let overflow = sa == i32::MIN && sb == -1;
    let mut link = 5;
    let mut next = PC.wrapping_add(4);
    let mut store = None;
    let mut branch = |taken: bool, offset: i32| {
        if taken {
            next = PC.wrapping_add_signed(offset);
        }
        None
    };
    let value = match name {
        "lui" => Some(0x1234_5000),
        "auipc" => Some(PC.wrapping_add(0x1234_5000)),
        "jal" | "jalr" => {
            link = 1;
            next = if name == "jal" {
                PC + 2048
            } else {
                a.wrapping_sub(4) & !1
            };
            Some(PC + 4)
        }
        "beq" => branch(a == b, -8),
        "bne" => branch(a != b, 16),
        "blt" => branch(sa < sb, 16),
        "bge" => branch(sa >= sb, 16),
        "bltu" => branch(a < b, 16),
        "bgeu" => branch(a >= b, 16),
        "lb" => Some(load(state, a.wrapping_sub(1), 1) as u8 as i8 as u32),
        "lh" => Some(load(state, a.wrapping_add(2), 2) as u16 as i16 as u32),
        "lw" => Some(load(state, a.wrapping_add(4), 4)),
        "lbu" => Some(load(state, a.wrapping_add(1), 1)),
        "lhu" => Some(load(state, a.wrapping_add(2), 2)),
        "sb" => {
            store = Some((a.wrapping_sub(1), 1));
            None
        }
        "sh" => {
            store = Some((a.wrapping_add(2), 2));
            None
        }
        "sw" => {
            store = Some((a.wrapping_add(4), 4));
            None
        }
        "fence" | "fence_tso" => None,
        "addi" => Some(a.wrapping_sub(5)),
        "slti" => Some((sa < imm).into()),
        "sltiu" => Some((a < imm as u32).into()),
        "xori" => Some(a ^ imm as u32),
        "ori" => Some(a | imm as u32),
        "andi" => Some(a & imm as u32),
        "slli" => Some(a << 7),
        "srli" => Some(a >> 7),
        "srai" => Some((sa >> 7) as u32),
        "add" => Some(a.wrapping_add(b)),
        "sub" => Some(a.wrapping_sub(b)),
        "sll" => Some(a << (b % 32)),
        "slt" => Some((sa < sb).into()),
        "sltu" => Some((a < b).into()),
        "xor" => Some(a ^ b),
        "srl" => Some(a >> (b % 32)),
        "sra" => Some((sa >> (b % 32)) as u32),
        "or" => Some(a | b),
        "and" => Some(a & b),
        "mul" => Some(a.wrapping_mul(b)),
        "mulh" => Some(((wa * wb) >> 32) as u32),
        "mulhsu" => Some(((wa * i64::from(b)) >> 32) as u32),
        "mulhu" => Some(((u64::from(a) * u64::from(b)) >> 32) as u32),
        "div" if b == 0 => Some(u32::MAX),
        "div" if overflow => Some(a),
        "div" => Some((sa / sb) as u32),
        "divu" => Some(if b == 0 { u32::MAX } else { a / b }),
        "rem" if b == 0 => Some(a),
        "rem" if overflow => Some(0),
        "rem" => Some((sa % sb) as u32),
        "remu" => Some(if b == 0 { a } else { a % b }),
        _ => panic!("no expected result for {name}"),
    };
    let mut after = state.clone();
    if let Some(value) = value {
        after.registers.insert(link, BitWord::new(value.into(), 32));
    }
    if let Some((address, bytes)) = store {
        for i in 0..bytes {
            let byte = BitWord::new((b >> (8 * i) & 0xff).into(), 8);
            let at = address.wrapping_add(i);
            after.memory.insert((at.into(), 8), byte);
        }
    }
    after
        .registers
        .insert(REG_PC.0.into(), BitWord::new(next.into(), 32));
    after
}

#[test]
fn llvm_encodings_decode_to_every_instruction() {
    let isa = isa();
    for (name, word) in WORDS {
        assert_eq!(decode_word(&isa, word).expect(name).name, name);
    }
    let named = |name: &str| WORDS.iter().any(|w| w.0 == name);
    for instruction in &isa.instructions {
        assert!(named(&instruction.name), "{} untested", instruction.name);
    }
}

/// Random registers, except x6 = `a` and x7 = `b`. The memory near `a` is random
/// and `word` is at the PC.
fn initial_state(rng: &mut StdRng, word: u32, a: u32, b: u32) -> MachineState {
    let mut state = MachineState::default();
    for r in 1..32 {
        let value = match r {
            6 => a,
            7 => b,
            _ => rng.random(),
        };
        state.registers.insert(r, BitWord::new(value.into(), 32));
    }
    state
        .registers
        .insert(REG_PC.0.into(), BitWord::new(PC.into(), 32));
    let data = (-4..12).map(|offset| (a.wrapping_add_signed(offset), rng.random()));
    for (at, byte) in data.chain((PC..).zip(word.to_le_bytes())) {
        state
            .memory
            .insert((at.into(), 8), BitWord::new(byte.into(), 8));
    }
    state
}

/// Runs each instruction from memory, as a little-endian machine without delay
/// slots. Misaligned accesses are allowed here, to test the effects at every
/// address.
#[test]
fn effects_match_the_manual() {
    let machine = Machine {
        strict_alignment: false,
        ..isa_riscv::machine()
    };
    // This also checks that no encodings overlap.
    let mut runner = Runner::new(&machine).unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    let edges = [
        0,
        1,
        4,
        31,
        32,
        0x7fff_ffff,
        0x8000_0000,
        0xffff_fffb,
        u32::MAX,
    ];
    let mut operands: Vec<(u32, u32)> = edges.iter().flat_map(|&a| edges.map(|b| (a, b))).collect();
    operands.extend((0..200).map(|_| (rng.random(), rng.random())));
    for (name, word) in WORDS {
        for &(a, b) in &operands {
            let mut state = initial_state(&mut rng, word, a, b);
            let want = expected(name, &state, a, b);
            let step = runner.step(&mut state).expect(name);
            assert_eq!(step.instruction.name, name);
            assert_eq!(state, want, "{name} a={a:08x} b={b:08x}");
        }
    }
}

#[test]
fn the_machine_requires_aligned_data() {
    let machine = isa_riscv::machine();
    let mut rng = StdRng::seed_from_u64(1);
    // Size in bytes. The offsets in `WORDS` are multiples of it.
    let sizes = [("lb", 1), ("lh", 2), ("lw", 4), ("lbu", 1), ("lhu", 2)];
    for (name, size) in sizes.into_iter().chain([("sb", 1), ("sh", 2), ("sw", 4)]) {
        let (_, word) = WORDS.into_iter().find(|w| w.0 == name).unwrap();
        for base in 0x1000..0x1004 {
            let mut state = initial_state(&mut rng, word, base, 0);
            let result = Runner::new(&machine).unwrap().step(&mut state).map(drop);
            let misaligned = matches!(
                result,
                Err(StepError::Eval(EvalError::Memory {
                    fault: Fault::Misaligned,
                    ..
                }))
            );
            assert_eq!(misaligned, base % size != 0, "{name} {base:#x}");
            assert_eq!(result.is_ok(), !misaligned, "{name} {base:#x}");
        }
    }
}

/// Compares two one-instruction programs on x5.
fn compare(left: u32, right: u32) -> Equivalence {
    let isa = isa();
    let program =
        |word| Program::from_instructions(vec![decode_word(&isa, word).expect("legal word")]);
    let (left, right) = (program(left), program(right));
    Z3EquivalenceManager::from_instructions_with_live_out_registers(
        &left,
        &right,
        &isa,
        vec![gpr(5)],
    )
    .try_compare(Duration::from_secs(20))
    .expect("Z3 timed out")
}

#[test]
fn z3_accepts_a_correct_rewrite_and_refutes_a_wrong_one() {
    let add = 0x0073_02b3; // add x5, x6, x7
    let swapped = 0x0063_82b3; // add x5, x7, x6
    let sub = 0x4073_02b3; // sub x5, x6, x7
    assert_eq!(compare(add, swapped), Equivalence::Equal);
    assert!(matches!(compare(add, sub), Equivalence::Unequal(_)));
}
