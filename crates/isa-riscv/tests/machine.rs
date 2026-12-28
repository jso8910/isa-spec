//! Standalone checks of the machine-mode core profile: Zicsr, ECALL, EBREAK,
//! MRET and the illegal-instruction trap.
//!
//! The expected results are written here from the Zicsr chapter and the
//! Machine-Level ISA, independently of the specification's effects.
use std::collections::BTreeSet;

use isa_riscv::{
    core_profile::Core,
    definitions::{REG_PC, core_definition, core_isa, decode_word, isa},
};
use isa_spec::{
    bit::Bit,
    evaluator::{PcConvention, PreparedInstruction},
    semantic_matching::{BitWord, MachineState},
};
use rand::{RngExt, SeedableRng, rngs::StdRng};

const PC: u32 = 0x8000_0100;
const ECALL: u32 = 0x0000_0073;
const EBREAK: u32 = 0x0010_0073;
const MRET: u32 = 0x3020_0073;

/// CSR name, address and the bits software can change in this profile.
const CSRS: [(&str, u32, u32); 7] = [
    ("mstatus", 0x300, 0x88), // MIE and MPIE
    ("mtvec", 0x305, !3),     // direct mode only
    ("mscratch", 0x340, !0),
    ("mepc", 0x341, !3), // IALIGN = 32
    ("mcause", 0x342, !0),
    ("mtval", 0x343, !0),
    ("mhartid", 0xf14, 0),
];
/// Mnemonic and funct3. The immediate forms have bit 2 set.
const CSR_OPS: [(&str, u32); 6] = [
    ("csrrw", 1),
    ("csrrs", 2),
    ("csrrc", 3),
    ("csrrwi", 5),
    ("csrrsi", 6),
    ("csrrci", 7),
];

fn csr_word(address: u32, source: u32, funct3: u32, rd: u32) -> u32 {
    address << 20 | source << 15 | funct3 << 12 | rd << 7 | 0x73
}

/// GPRs, PC and CSRs in [`CSRS`] order. `x[0]` stays zero.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hart {
    x: [u32; 32],
    pc: u32,
    csr: [u32; 7],
}

impl Hart {
    /// A state software and traps can reach, apart from the free hart ID.
    fn random(rng: &mut StdRng) -> Self {
        let mut x: [u32; 32] = rng.random();
        x[0] = 0;
        let mut csr: [u32; 7] = rng.random();
        for (value, (_, _, mask)) in csr.iter_mut().zip(CSRS).take(6) {
            *value &= mask;
        }
        csr[0] |= 0x1800; // MPP is always M
        Self { x, pc: PC, csr }
    }

    fn get(&self, name: &str) -> u32 {
        self.csr[index(name)]
    }

    fn set(&mut self, name: &str, value: u32) {
        self.csr[index(name)] = value;
    }

    fn trap(&mut self, cause: u32, value: u32) {
        self.set("mepc", self.pc);
        self.set("mcause", cause);
        self.set("mtval", value);
        let status = self.get("mstatus");
        let mpie = if status & 8 != 0 { 0x80 } else { 0 };
        self.set("mstatus", status & !0x88 | mpie);
        self.pc = self.get("mtvec");
    }

    fn mret(&mut self) {
        let status = self.get("mstatus");
        let mie = if status & 0x80 != 0 { 8 } else { 0 };
        self.set("mstatus", status & !8 | 0x80 | mie);
        self.pc = self.get("mepc");
    }

    fn to_state(&self, core: &Core) -> MachineState {
        let mut state = MachineState::default();
        let mut put = |id: u8, value: u32| {
            state
                .registers
                .insert(id.into(), BitWord::new(value.into(), 32));
        };
        // x0 is absent, so any access to it is an error.
        (1..32).for_each(|r| put(r, self.x[usize::from(r)]));
        put(REG_PC.0, self.pc);
        for ((name, ..), value) in CSRS.iter().zip(self.csr) {
            put(core.register(core.named(name)).identifier, value);
        }
        state
    }
}

fn index(name: &str) -> usize {
    CSRS.iter().position(|c| c.0 == name).expect("known CSR")
}

fn check(core: &Core, instruction: &PreparedInstruction, before: &Hart, after: &Hart, what: &str) {
    let mut state = before.to_state(core);
    PcConvention::RV32
        .step(instruction, &mut state)
        .expect(what);
    assert_eq!(state, after.to_state(core), "{what} from {before:x?}");
}

#[test]
fn llvm_encodings_match_the_encoder() {
    // `llvm-mc -triple=riscv32 -mattr=+zicsr -M no-aliases`, LLVM 23.1.7.
    let from_llvm = [
        (0x3403_12f3, csr_word(0x340, 6, 1, 5)), // csrrw x5, mscratch, x6
        (0x3403_22f3, csr_word(0x340, 6, 2, 5)), // csrrs x5, mscratch, x6
        (0x3403_32f3, csr_word(0x340, 6, 3, 5)), // csrrc x5, mscratch, x6
        (0x340a_d2f3, csr_word(0x340, 21, 5, 5)), // csrrwi x5, mscratch, 21
        (0x340a_e2f3, csr_word(0x340, 21, 6, 5)), // csrrsi x5, mscratch, 21
        (0x340a_f2f3, csr_word(0x340, 21, 7, 5)), // csrrci x5, mscratch, 21
        (0x3003_12f3, csr_word(0x300, 6, 1, 5)), // csrrw x5, mstatus, x6
        (0x3053_12f3, csr_word(0x305, 6, 1, 5)), // csrrw x5, mtvec, x6
        (0x3413_12f3, csr_word(0x341, 6, 1, 5)), // csrrw x5, mepc, x6
        (0x3423_12f3, csr_word(0x342, 6, 1, 5)), // csrrw x5, mcause, x6
        (0x3433_12f3, csr_word(0x343, 6, 1, 5)), // csrrw x5, mtval, x6
        (0xf140_22f3, csr_word(0xf14, 0, 2, 5)), // csrrs x5, mhartid, x0
    ];
    for (llvm, encoded) in from_llvm {
        assert_eq!(llvm, encoded, "{llvm:08x}");
    }
}

#[test]
fn every_machine_instruction_is_tested() {
    let tested: BTreeSet<_> = CSR_OPS
        .iter()
        .map(|op| op.0)
        .chain(["ecall", "ebreak", "mret"])
        .collect();
    let definition = core_definition(&Core::machine());
    let defined: BTreeSet<_> = definition
        .instructions
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(tested, defined);
    assert_eq!(definition.registers.len(), CSRS.len());
    assert_eq!(definition.traps.len(), 1);
}

#[test]
fn csr_instructions_match_the_manual() {
    let core = Core::machine();
    let isa = core_isa(&core);
    let mut rng = StdRng::seed_from_u64(2);
    for (name, funct3) in CSR_OPS {
        for (i, (csr, address, mask)) in CSRS.into_iter().enumerate() {
            // x0 or a zero immediate, distinct registers, and rd = rs1.
            for (source, rd) in [(0, 0), (0, 5), (6, 0), (6, 5), (5, 5), (31, 7)] {
                let word = csr_word(address, source, funct3, rd);
                let what = format!("{name} {csr} source={source} rd={rd}");
                let write_only = funct3 & 3 == 1;
                let writes = write_only || source != 0;
                let decoded = decode_word(&isa, word);
                // Writing a read-only CSR is illegal, even with equal bits.
                if csr == "mhartid" && writes {
                    assert_eq!(decoded, None, "{what}");
                    continue;
                }
                let decoded = decoded.expect(&what);
                assert_eq!(decoded.name, name, "{what}");
                let instruction = PreparedInstruction::new(&decoded, &isa).expect(&what);
                for _ in 0..50 {
                    let before = Hart::random(&mut rng);
                    let old = before.csr[i];
                    let operand = if funct3 & 4 != 0 {
                        source
                    } else {
                        before.x[source as usize]
                    };
                    let new = match funct3 & 3 {
                        1 => operand,
                        2 => old | operand,
                        _ => old & !operand,
                    };
                    let mut after = before.clone();
                    if writes {
                        after.csr[i] = old & !mask | new & mask;
                    }
                    if rd != 0 {
                        after.x[rd as usize] = old;
                    }
                    after.pc += 4;
                    check(&core, &instruction, &before, &after, &what);
                    // Rewriting the old value would leave the same state, but
                    // the manual requires that no write happens at all.
                    let id = core.register(core.named(csr)).identifier;
                    let written = instruction
                        .writes(&before.to_state(&core))
                        .expect(&what)
                        .registers()
                        .iter()
                        .any(|(register, _)| register.value == id.into());
                    assert_eq!(written, writes, "{what}");
                }
            }
        }
    }
}

#[test]
fn traps_and_mret_match_the_manual() {
    let core = Core::machine();
    let isa = core_isa(&core);
    let definition = core_definition(&core);
    let illegal = definition.trap("illegal_instruction").expect("trap");
    let illegal_isa = illegal.evaluation_isa(&isa);
    let prepare = |name: &str, word| {
        let decoded = decode_word(&isa, word).expect(name);
        assert_eq!(decoded.name, name);
        PreparedInstruction::new(&decoded, &isa).expect(name)
    };
    let ecall = prepare("ecall", ECALL);
    let ebreak = prepare("ebreak", EBREAK);
    let mret = prepare("mret", MRET);
    let mut rng = StdRng::seed_from_u64(3);
    for _ in 0..500 {
        let before = Hart::random(&mut rng);

        let mut after = before.clone();
        after.trap(11, 0);
        check(&core, &ecall, &before, &after, "ecall");

        let mut after = before.clone();
        after.trap(3, 0);
        check(&core, &ebreak, &before, &after, "ebreak");

        let mut after = before.clone();
        after.mret();
        check(&core, &mret, &before, &after, "mret");

        // mtval holds the faulting word.
        let word: u32 = rng.random();
        let bits: [Bit; 32] = std::array::from_fn(|i| {
            if word >> (31 - i) & 1 != 0 {
                Bit::High
            } else {
                Bit::Low
            }
        });
        let decoded = illegal.decode(&bits).expect("any word can fault");
        let instruction = PreparedInstruction::new(&decoded, &illegal_isa).expect("illegal");
        let mut after = before.clone();
        after.trap(2, word);
        check(&core, &instruction, &before, &after, "illegal instruction");
    }
}

#[test]
fn undefined_system_words_do_not_decode() {
    let machine = core_isa(&Core::machine());
    let base = isa();
    let illegal = [
        csr_word(0x301, 6, 1, 5), // misa is not declared
        csr_word(0x340, 6, 0, 5), // funct3 0 and 4 are not Zicsr
        csr_word(0x340, 6, 4, 5),
        0x1020_0073, // sret
        0x1050_0073, // wfi
        ECALL | 1 << 7,
        MRET | 1 << 15,
    ];
    for word in illegal {
        assert_eq!(decode_word(&machine, word), None, "{word:08x}");
    }
    // Nothing from the profile leaks into the base specification.
    for word in [ECALL, EBREAK, MRET, csr_word(0x340, 6, 1, 5)] {
        assert!(decode_word(&machine, word).is_some(), "{word:08x}");
        assert_eq!(decode_word(&base, word), None, "{word:08x}");
    }
}
