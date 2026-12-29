//! Records what QEMU does with random instructions. See [`crate::execution`].
use std::{collections::BTreeMap, env, fs, ops::Range, process::Command};

use isa_spec::{
    evaluator::Runner,
    machine::Machine,
    syntax::{AsmForm, ResolvedSyntax},
};
use rand::{RngExt, SeedableRng, rngs::StdRng};

use crate::{
    execution::{NoRun, Run, Source, Values, code, evaluate},
    random_words,
};

/// The memory that a case can use, `arena` of `scripts/qemu-runner.c`. The
/// middle is far enough from both ends for every offset in an instruction.
const ARENA: Range<u32> = 0x0400_0000..0x0400_4000;
const MIDDLE: Range<u32> = 0x0400_1800..0x0400_2800;
/// Where QEMU may keep the runner, its stack and code of its own. A jump into
/// it would not cause a signal.
const OCCUPIED: [Range<u32>; 2] = [0x4000_0000..0x8000_0000, 0xffff_0000..u32::MAX];
/// Words and starting states that are tried for each form.
const WORDS: usize = 4000;
const STATES: usize = 100;

/// What of an instruction QEMU can check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    Everything,
    /// Not the flags, so the recorded runs do not mention them.
    WithoutFlags,
    Nothing,
}

pub struct Recording<'a> {
    pub machine: &'a Machine,
    pub syntax: &'a ResolvedSyntax<'a>,
    /// Registers of one bit, and their bit in the status register.
    pub flags: &'a [(u32, u32)],
    /// An instruction that is not allowed, for memory that a case does not use.
    pub filler: u32,
    /// The program and its arguments, for one form.
    pub qemu: &'a dyn Fn(&str) -> Vec<&'static str>,
    /// What to compare for a word of a form.
    pub comparison: &'a dyn Fn(&AsmForm, u32) -> Comparison,
    /// Words and register values to compare and write down in any case.
    pub special: &'a [(u32, [(u32, u32); 2])],
    /// Random cases of each form to compare, and how many of them to write down.
    pub cases: usize,
    pub kept: usize,
}

/// A starting state. Its memory is a function of the address, so that only the
/// bytes that an instruction reads are ever made.
struct Start {
    registers: BTreeMap<u32, u32>,
    seed: u64,
}

impl Source for Start {
    fn register(&self, identifier: u32) -> Option<u32> {
        self.registers.get(&identifier).copied()
    }

    fn byte(&self, address: u32) -> Option<u8> {
        // Whole words, so that a load can also find limits and addresses.
        let seed = self.seed ^ u64::from(address / 4);
        let word = || random_value(&mut StdRng::seed_from_u64(seed));
        let byte = || word().to_le_bytes()[address as usize % 4];
        ARENA.contains(&address).then(byte)
    }

    fn can_store(&self, address: u32) -> bool {
        ARENA.contains(&address)
    }
}

/// Often a limit or an address in the arena.
fn random_value(rng: &mut StdRng) -> u32 {
    const LIMITS: [u32; 10] = [
        0,
        1,
        31,
        32,
        33,
        0x7fff,
        0xffff_8000,
        0x7fff_ffff,
        0x8000_0000,
        u32::MAX,
    ];
    match rng.random_range(0..8) {
        0..3 => rng.random_range(MIDDLE) & !3,
        3 => rng.random_range(MIDDLE),
        4 => LIMITS[rng.random_range(0..LIMITS.len())],
        5 => rng.random_range(0..256),
        _ => rng.random(),
    }
}

struct Case {
    ours: Run,
    start: Start,
    has_flags: bool,
    is_special: bool,
}

impl Recording<'_> {
    /// Compares every form in QEMU, and writes some runs of each to a file.
    /// The environment variable `QEMU_RUNNER` is the path of
    /// `scripts/qemu-runner.c`, compiled for this ISA.
    pub fn record(&self, file: &str) {
        let cases = self.cases();
        let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (index, case) in cases.iter().enumerate() {
            let qemu = (self.qemu)(&case.ours.form);
            groups.entry(qemu).or_default().push(index);
        }
        let mut found = BTreeMap::new();
        for (qemu, indexes) in groups {
            let group: Vec<_> = indexes.iter().map(|&index| &cases[index]).collect();
            found.extend(indexes.iter().copied().zip(self.run(&qemu, &group)));
        }

        let program = (self.qemu)(&self.syntax.forms[0].form.name)[0];
        let version = Command::new(program).arg("--version").output().unwrap();
        let version = String::from_utf8(version.stdout).unwrap();
        let mut lines = format!(
            "# Made by scripts/qemu-fixtures.sh with {}. `Run` in \
             crates/isa-testing/src/execution.rs describes a line.\n",
            version.lines().next().unwrap()
        );
        let mut different = 0;
        for form in &self.syntax.forms {
            let name = &form.form.name;
            let of_form = cases.iter().zip(found.values());
            let mut of_form: Vec<_> = of_form.filter(|(c, _)| c.ours.form == *name).collect();
            // A difference must not be lost, so it comes first.
            of_form.sort_by_key(|(case, theirs)| case.ours.has_result_of(theirs));
            if let Some((case, theirs)) = of_form.first()
                && !case.ours.has_result_of(theirs)
            {
                different += 1;
                println!("QEMU {theirs}\nours {}", case.ours);
            }
            // Some of each kind: with and without a jump, and with and without
            // a change.
            let mut of_kind = BTreeMap::new();
            of_form.sort_by_cached_key(|(case, theirs)| {
                let kind = (
                    theirs.next != theirs.address + 4,
                    theirs.written != Values::default(),
                );
                let earlier = of_kind.entry(kind).or_insert(0);
                *earlier += 1;
                let is_same = case.ours.has_result_of(theirs);
                (!case.is_special, is_same, *earlier)
            });
            let special = of_form.iter().filter(|(case, _)| case.is_special);
            let kept = self.kept + special.count();
            for (_, theirs) in of_form.iter().take(kept) {
                lines += &format!("{theirs}\n");
            }
        }
        println!("{} runs, {different} forms differ", cases.len());
        fs::write(file, lines).unwrap();
        assert_eq!(different, 0, "forms differ");
    }

    fn cases(&self) -> Vec<Case> {
        let mut rng = StdRng::seed_from_u64(1);
        let mut runner = Runner::new(self.machine).unwrap();
        let mut cases = vec![];
        let mut counts = vec![0; self.syntax.forms.len()];
        let mut without_effect = counts.clone();
        let mut undefined = BTreeMap::new();
        random_words(self.syntax, WORDS, |form, word| {
            let word = word as u32;
            let asm = &self.syntax.forms[form].form;
            let name = &asm.name;
            let comparison = (self.comparison)(asm, word);
            if comparison == Comparison::Nothing {
                return;
            }
            for _ in 0..STATES {
                if counts[form] == self.cases {
                    break;
                }
                let start = self.random_start(&mut rng);
                let address = rng.random_range(MIDDLE) & !3;
                let instruction = (&**name, word, address);
                let ours = match evaluate(self.machine, &mut runner, instruction, &start) {
                    Ok(ours) => ours,
                    Err(NoRun::Undefined(reason)) => {
                        *undefined.entry(reason).or_insert(0) += 1;
                        continue;
                    }
                    Err(NoRun::Failed(_)) => continue,
                };
                // A jump to a random address is often not visible. Without this limit,
                // conditions that are false could fill all cases.
                if !ours.has_effect() && without_effect[form] == self.cases / 2 {
                    continue;
                }
                if self.is_visible(&ours) {
                    without_effect[form] += usize::from(!ours.has_effect());
                    cases.push(Case {
                        ours,
                        start,
                        has_flags: comparison == Comparison::Everything,
                        is_special: false,
                    });
                    counts[form] += 1;
                    break;
                }
            }
        });
        println!("cases left out because the manual does not define them: {undefined:#?}");
        self.print_fewest(&counts, "cases");
        let with_effect = counts.iter().zip(&without_effect).map(|(all, w)| all - w);
        self.print_fewest(&with_effect.collect::<Vec<_>>(), "cases with an effect");
        for (word, registers) in self.special {
            let mut start = self.random_start(&mut rng);
            start.registers.extend(*registers);
            let form = self.syntax.decode((*word).into(), 32).unwrap().form;
            let name = &self.syntax.forms[form].form.name;
            let instruction = (&**name, *word, MIDDLE.start);
            let ours = evaluate(self.machine, &mut runner, instruction, &start).unwrap();
            assert!(self.is_visible(&ours), "{ours}");
            cases.push(Case {
                ours,
                start,
                has_flags: true,
                is_special: true,
            });
        }
        cases
    }

    /// The forms with the fewest cases, without those that are not compared.
    fn print_fewest(&self, counts: &[usize], what: &str) {
        let names = self.syntax.forms.iter().map(|form| &form.form.name);
        let mut forms: Vec<_> = counts.iter().zip(names).filter(|(n, _)| **n > 0).collect();
        forms.sort();
        println!(
            "forms with the fewest {what}: {:?}",
            &forms[..forms.len().min(30)]
        );
    }

    fn random_start(&self, rng: &mut StdRng) -> Start {
        let isa = &self.machine.isa;
        let registers = isa.registers.iter().filter(|r| **r != isa.pc);
        // Often few different values, so that comparisons also find equal ones.
        let few = [(); 3].map(|()| random_value(rng));
        let use_few = rng.random();
        let mut value = |width| match width {
            32 if use_few => few[rng.random_range(0..few.len())],
            32 => random_value(rng),
            _ => rng.random_range(0..1 << width),
        };
        let registers = registers.map(|r| (r.identifier.into(), value(r.width)));
        Start {
            registers: registers.collect(),
            seed: rng.random(),
        }
    }

    /// Whether the next instruction is certain to cause a signal, and the case
    /// does not change its own instruction.
    fn is_visible(&self, run: &Run) -> bool {
        let used = |at: u32| {
            let own = run.address..run.address + 4;
            own.contains(&at)
                || run.read.memory.contains_key(&at)
                || run.written.memory.contains_key(&at)
        };
        let next = run.next;
        next.is_multiple_of(self.machine.instruction_alignment)
            && !OCCUPIED.iter().any(|range| range.contains(&next))
            && !(next..=next.saturating_add(3)).any(used)
            && !(run.address..run.address + 4).any(|at| run.written.memory.contains_key(&at))
    }

    /// Runs the cases in QEMU. The first word of the input fills the memory. The
    /// words of a case are the PC, the status register, 32 registers, the number
    /// of bytes in memory, and the address and value of each. The words of its
    /// result are the signal, the PC, the status register, 32 registers, the
    /// number of changed bytes, and the address and value of each.
    fn run(&self, qemu: &[&str], cases: &[&Case]) -> Vec<Run> {
        let mut input = vec![self.filler];
        for Case { ours, start, .. } in cases {
            let flags = self.flags.iter();
            let status = flags.fold(0, |all, (flag, bit)| all | start.registers[flag] << bit);
            input.extend([ours.address, status]);
            input.extend((0..32).map(|r| start.registers.get(&r).copied().unwrap_or(0)));
            let memory = self.memory(ours);
            input.push(memory.len() as u32);
            input.extend(memory.iter().flat_map(|(at, byte)| [*at, (*byte).into()]));
        }
        let bytes: Vec<u8> = input.iter().flat_map(|word| word.to_le_bytes()).collect();
        let runner = env::var("QEMU_RUNNER").expect("the path of the runner");
        let file = format!("{runner}.cases");
        fs::write(&file, bytes).unwrap();

        // An instruction that jumps into the runner could run forever.
        let mut command = Command::new("timeout");
        command.args(["120", "prlimit", "--data=4294967296"]);
        command.args(qemu).arg(&runner);
        command.stdin(fs::File::open(&file).unwrap());
        let output = command.output().unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "{command:?}: {} {errors}",
            output.status
        );
        let words = output.stdout.chunks_exact(4);
        let mut words = words.map(|word| u32::from_le_bytes(word.try_into().unwrap()));
        let mut next = || words.next().expect("a result for each case");
        let mut results = vec![];
        for case in cases {
            let (_signal, pc, status) = (next(), next(), next());
            let registers = std::array::from_fn(|_| next());
            let changed = (0..next()).map(|_| (next(), next() as u8)).collect();
            results.push(self.theirs(case, pc, status, &registers, &changed));
        }
        results
    }

    /// The bytes that a case sets. All others are the filler.
    fn memory(&self, run: &Run) -> BTreeMap<u32, u8> {
        let mut memory = code(self.machine, run.word, run.address);
        memory.extend(&run.read.memory);
        memory
    }

    /// What QEMU changed, and its values of everything that the evaluator wrote.
    fn theirs(
        &self,
        Case {
            ours,
            start,
            has_flags,
            ..
        }: &Case,
        next: u32,
        status: u32,
        registers: &[u32; 32],
        changed: &BTreeMap<u32, u8>,
    ) -> Run {
        let mut written = Values::default();
        for (&register, &before) in &start.registers {
            let flag = self.flags.iter().find(|(flag, _)| *flag == register);
            let after = match flag {
                Some((_, bit)) => status >> bit & 1,
                None => registers[register as usize],
            };
            if flag.is_some() && !has_flags {
                continue;
            }
            if after != before || ours.written.registers.contains_key(&register) {
                written.registers.insert(register, after);
            }
        }
        let before = self.memory(ours);
        for &at in ours.written.memory.keys() {
            let filler = self.filler.to_le_bytes()[at as usize % 4];
            let byte = before.get(&at).copied().unwrap_or(filler);
            written.memory.insert(at, byte);
        }
        written.memory.extend(changed);
        Run {
            next,
            written,
            ..ours.clone()
        }
    }
}
