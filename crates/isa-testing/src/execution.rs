//! Runs of single instructions, compared with QEMU.
//!
//! [`record`](crate::recording::record) runs random instructions in QEMU's user mode and in our
//! evaluator, and writes down what both read and what QEMU did.
//! [`check_runs`] repeats the evaluator's part from these lines, so only
//! `scripts/qemu-fixtures.sh` needs QEMU. See `docs/evaluator.md`.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::{self, Display, Formatter},
};

use isa_spec::{
    evaluator::{Fault, ReadState, Runner, State, StepError},
    instruction_semantics::{Effect, Expr, RegisterValue, bool_const, not_expr},
    isa_specification::DecodedInstruction,
    machine::{Machine, word_to_bits},
    semantic_matching::BitWord,
    syntax::ResolvedSyntax,
};
/// Registers by identifier, and bytes by address.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values {
    pub registers: BTreeMap<u32, u32>,
    pub memory: BTreeMap<u32, u8>,
}

/// What one instruction read, and what it did.
///
/// The text is `FORM WORD ADDRESS | READ | NEXT WRITTEN`. A register is
/// `IDENTIFIER=VALUE`, and consecutive bytes are `ADDRESS:BYTES`. All but the
/// identifier is hexadecimal. The PC is only in `address` and `next`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub form: String,
    pub word: u32,
    pub address: u32,
    /// Without the bytes of the instruction itself.
    pub read: Values,
    /// The address of the next instruction.
    pub next: u32,
    pub written: Values,
}

impl Display for Values {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        for (register, value) in &self.registers {
            write!(f, " {register}={value:x}")?;
        }
        let mut end = None;
        for (&address, byte) in &self.memory {
            if end != Some(address) {
                write!(f, " {address:x}:")?;
            }
            write!(f, "{byte:02x}")?;
            end = address.checked_add(1);
        }
        Ok(())
    }
}

impl Display for Run {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let Run {
            form,
            word,
            address,
            ..
        } = self;
        write!(
            f,
            "{form} {word:08x} {address:x} |{} | {:x}{}",
            self.read, self.next, self.written
        )
    }
}

fn hexadecimal(text: &str) -> u32 {
    u32::from_str_radix(text, 16).expect(text)
}

impl Values {
    fn parse<'t>(texts: impl Iterator<Item = &'t str>) -> Self {
        let mut values = Self::default();
        for text in texts {
            if let Some((register, value)) = text.split_once('=') {
                let register = register.parse().expect(text);
                values.registers.insert(register, hexadecimal(value));
            } else {
                let (address, bytes) = text.split_once(':').expect(text);
                for (address, at) in (hexadecimal(address)..).zip((0..bytes.len()).step_by(2)) {
                    let byte = hexadecimal(&bytes[at..at + 2]) as u8;
                    values.memory.insert(address, byte);
                }
            }
        }
        values
    }
}

impl Run {
    pub(crate) fn has_result_of(&self, other: &Self) -> bool {
        (self.next, &self.written) == (other.next, &other.written)
    }

    /// Whether it did anything but go on with the next instruction, such as a
    /// branch that is not taken.
    pub(crate) fn has_effect(&self) -> bool {
        self.next != self.address + 4 || self.written != Values::default()
    }

    fn parse(line: &str) -> Self {
        let parts: Vec<_> = line.split('|').map(str::split_whitespace).collect();
        let [head, read, mut after] = <[_; 3]>::try_from(parts).expect(line);
        let [form, word, address] = <[_; 3]>::try_from(head.collect::<Vec<_>>()).expect(line);
        Self {
            form: form.into(),
            word: hexadecimal(word),
            address: hexadecimal(address),
            read: Values::parse(read),
            next: hexadecimal(after.next().expect(line)),
            written: Values::parse(after),
        }
    }
}

/// Where an instruction reads from. Without a value, it cannot run.
pub(crate) trait Source {
    fn register(&self, identifier: u32) -> Option<u32>;
    fn byte(&self, address: u32) -> Option<u8>;
    fn can_store(&self, address: u32) -> bool;
}

/// What an earlier run read, and nothing else.
impl Source for Values {
    fn register(&self, identifier: u32) -> Option<u32> {
        self.registers.get(&identifier).copied()
    }

    fn byte(&self, address: u32) -> Option<u8> {
        self.memory.get(&address).copied()
    }

    fn can_store(&self, _: u32) -> bool {
        true
    }
}

/// A state that remembers every access of one instruction.
struct Observed<'a> {
    machine: &'a Machine,
    source: &'a dyn Source,
    code: BTreeMap<u32, u8>,
    pc: u32,
    read: RefCell<Values>,
    written: Values,
}

impl ReadState for Observed<'_> {
    fn read_register(&self, selector: BitWord) -> Result<BitWord, Fault> {
        let width = self.register_width(selector)?;
        let identifier = selector.value as u32;
        let value = if identifier == pc(self.machine) {
            self.pc
        } else {
            let value = self.source.register(identifier).ok_or(Fault::Unmapped)?;
            self.read.borrow_mut().registers.insert(identifier, value);
            value
        };
        Ok(BitWord::new(value.into(), width))
    }

    fn register_width(&self, selector: BitWord) -> Result<u16, Fault> {
        let isa = &self.machine.isa;
        let mut registers = isa.registers.iter().chain([&isa.pc]);
        let found = registers.find(|r| u128::from(r.identifier) == selector.value);
        Ok(found.ok_or(Fault::Unmapped)?.width.into())
    }

    fn read_byte(&self, address: u128) -> Result<u8, Fault> {
        let address = address as u32;
        if let Some(byte) = self.code.get(&address) {
            return Ok(*byte);
        }
        let byte = self.source.byte(address).ok_or(Fault::Unmapped)?;
        self.read.borrow_mut().memory.insert(address, byte);
        Ok(byte)
    }

    fn check_store(&self, address: u128) -> Result<(), Fault> {
        let can_store = self.source.can_store(address as u32);
        can_store.then_some(()).ok_or(Fault::Unmapped)
    }
}

impl State for Observed<'_> {
    fn write_register(&mut self, selector: BitWord, value: BitWord) {
        let (identifier, value) = (selector.value as u32, value.value as u32);
        if identifier == pc(self.machine) {
            self.pc = value;
        } else {
            self.written.registers.insert(identifier, value);
        }
    }

    fn write_byte(&mut self, address: u128, value: u8) {
        self.written.memory.insert(address as u32, value);
    }
}

fn pc(machine: &Machine) -> u32 {
    machine.isa.pc.identifier.into()
}

pub(crate) fn code(machine: &Machine, word: u32, address: u32) -> BTreeMap<u32, u8> {
    let bits = word_to_bits(word.into(), 32);
    let bytes = machine.instruction_endianness.bytes_from_bits(&bits);
    (address..).zip(bytes.unwrap()).collect()
}

/// Why there is no run to compare.
#[derive(Debug)]
pub(crate) enum NoRun {
    /// The manual does not define this case.
    Undefined(String),
    Failed(StepError),
}

impl Display for NoRun {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Undefined(reason) => write!(f, "{reason}"),
            Self::Failed(error) => write!(f, "{error}"),
        }
    }
}

/// Runs one instruction in the evaluator. `runner` belongs to `machine`.
pub(crate) fn evaluate(
    machine: &Machine,
    runner: &mut Runner,
    (form, word, address): (&str, u32, u32),
    source: &dyn Source,
) -> Result<Run, NoRun> {
    let mut state = Observed {
        machine,
        source,
        code: code(machine, word, address),
        pc: address,
        read: RefCell::default(),
        written: Values::default(),
    };
    let step = runner.step(&mut state).map_err(NoRun::Failed)?;
    if let Some(reason) = step.undefined {
        return Err(NoRun::Undefined(reason));
    }
    Ok(Run {
        form: form.into(),
        word,
        address,
        read: state.read.into_inner(),
        next: state.pc,
        written: state.written,
    })
}

fn runs(records: &str) -> impl Iterator<Item = Run> {
    let lines = records.lines().filter(|line| !line.starts_with('#'));
    lines.map(Run::parse)
}

/// What the evaluator does, or why it cannot run, if that differs from QEMU.
fn difference(machine: &Machine, runner: &mut Runner, run: &Run) -> Option<Result<Run, NoRun>> {
    let instruction = (&*run.form, run.word, run.address);
    let ours = evaluate(machine, runner, instruction, &run.read);
    let is_same = ours.as_ref().is_ok_and(|ours| ours.has_result_of(run));
    (!is_same).then_some(ours)
}

/// Repeats the recorded runs in the evaluator. All must do what QEMU did.
pub fn check_runs(machine: &Machine, records: &str) {
    let mut runner = Runner::new(machine).unwrap();
    let different = runs(records).filter_map(|run| {
        let ours = difference(machine, &mut runner, &run)?;
        Some(match ours {
            Ok(ours) => format!("QEMU {run}\nours {ours}"),
            Err(reason) => format!("QEMU {run}\nours: {reason}"),
        })
    });
    let different: Vec<_> = different.collect();
    assert!(different.is_empty(), "{}", different.join("\n"));
}

/// Checks that the recorded runs cover every form, except for those in `left_out`.
/// Each needs the cases of [`missing_cases`].
pub fn check_coverage(
    machine: &Machine,
    syntax: &ResolvedSyntax,
    records: &str,
    left_out: &[String],
) {
    let mut recorded: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for run in runs(records) {
        recorded.entry(run.form.clone()).or_default().push(run);
    }
    let names = syntax.forms.iter().map(|form| &form.form.name);
    let missing: Vec<_> = names
        .filter(|name| !recorded.contains_key(*name))
        .cloned()
        .collect();
    assert_eq!(missing, left_out);
    let wrong = missing_cases(machine, &recorded);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A form needs a run with an effect, if it can have any. If some of its words only
/// have effects under a condition, such as the one of a branch, it also needs a run
/// without an effect. Returns the forms that lack one, and whether that is the run
/// with an effect.
fn missing_cases(machine: &Machine, recorded: &BTreeMap<String, Vec<Run>>) -> Vec<(String, bool)> {
    let mut missing = vec![];
    for (form, runs) in recorded {
        let guards: Vec<_> = runs.iter().map(|run| guards(machine, run)).collect();
        let can_have_effect = guards.iter().any(|guards| !guards.is_empty());
        // Each word alone, because `bgeu` with `x0` as its second register always
        // jumps, and says nothing about the others.
        let is_conditional = guards
            .iter()
            .any(|guards| !guards.is_empty() && !guards.contains(&bool_const(true)));
        for (is_needed, has_effect) in [(can_have_effect, true), (is_conditional, false)] {
            if is_needed && !runs.iter().any(|run| run.has_effect() == has_effect) {
                missing.push((form.clone(), has_effect));
            }
        }
    }
    missing
}

/// Checks that [`check_coverage`] would notice it if a condition was never false:
/// without all runs that have no effect, it must report just the forms that
/// `is_conditional` names. The same for a condition that is never true.
pub fn check_missing_cases_are_noticed(
    machine: &Machine,
    records: &str,
    is_conditional: impl Fn(&str) -> bool,
) {
    for kept in [true, false] {
        let mut recorded: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for run in runs(records).filter(|run| run.has_effect() == kept) {
            recorded.entry(run.form.clone()).or_default().push(run);
        }
        let mut noticed = missing_cases(machine, &recorded);
        // Forms without a condition can have words without any effect.
        noticed.retain(|(form, _)| kept || is_conditional(form));
        let forms: BTreeSet<_> = runs(records).map(|run| run.form).collect();
        let expected = forms.into_iter().filter(|form| is_conditional(form));
        let expected: Vec<_> = expected.map(|form| (form, !kept)).collect();
        assert_eq!(noticed, expected);
    }
}

/// The guards of the effects of an instruction, without those that its encoding
/// makes false.
fn guards(machine: &Machine, run: &Run) -> Vec<Expr> {
    let instruction = decode(machine, run);
    let mut instructions = machine.isa.instructions.iter();
    let definition = instructions.find(|i| i.name == instruction.name).unwrap();
    let effects = definition.effects.iter();
    let guards = effects.map(|effect| known_guard(effect, &instruction));
    guards.filter(|guard| *guard != bool_const(false)).collect()
}

fn known_guard(effect: &Effect, instruction: &DecodedInstruction) -> Expr {
    let (Effect::WriteRegister { guard, .. } | Effect::WriteMemory { guard, .. }) = effect;
    guard.clone().collapse_and_canonicalize(instruction)
}

fn decode(machine: &Machine, run: &Run) -> DecodedInstruction {
    let bits = word_to_bits(run.word.into(), 32);
    machine.isa.decode(&bits).unwrap()
}

/// Makes a mistake in one effect of each instruction, and checks that the
/// recorded runs notice it for each form in the assembly syntax that has a run
/// with the effect. The effect is missing, or every bit of its value is inverted.
pub fn check_mistakes_are_noticed(machine: &Machine, records: &str) {
    let runs: Vec<_> = runs(records)
        .filter(Run::has_effect)
        .map(|run| (decode(machine, &run), run))
        .collect();
    let instructions = &machine.isa.instructions;
    let effects: HashMap<_, _> = instructions.iter().map(|i| (&i.name, &i.effects)).collect();
    // Whether the encoding allows the effect: ARM's stores also have the effect
    // of a load, which never happens.
    let has_effect = |instruction: &DecodedInstruction, index: usize| {
        let effect = effects[&instruction.name].get(index);
        effect.is_some_and(|effect| known_guard(effect, instruction) != bool_const(false))
    };

    for index in 0..effects.values().map(|e| e.len()).max().unwrap() {
        let runs: Vec<_> = runs.iter().filter(|(i, _)| has_effect(i, index)).collect();
        for is_missing in [true, false] {
            let mut wrong = machine.clone();
            // An instruction without its effect cannot have a cost that depends on it.
            wrong.costs.clear();
            for instruction in &mut wrong.isa.instructions {
                let effects = &mut instruction.effects;
                if index >= effects.len() {
                    continue;
                }
                if is_missing {
                    effects.remove(index);
                    continue;
                }
                match &mut effects[index] {
                    // An unknown value stays one: the evaluator refuses it either way.
                    Effect::WriteRegister { value, .. } => {
                        *value = match value {
                            RegisterValue::Known(value) => not_expr(value.clone()).into(),
                            RegisterValue::KnownIf { condition, value } => RegisterValue::KnownIf {
                                condition: condition.clone(),
                                value: not_expr(value.clone()),
                            },
                        }
                    }
                    Effect::WriteMemory { value, .. } => *value = not_expr(value.clone()),
                }
            }
            let mut runner = Runner::new(&wrong).unwrap();
            let mut unnoticed = BTreeSet::new();
            let mut noticed = BTreeSet::new();
            for (_, run) in &runs {
                match difference(&wrong, &mut runner, run) {
                    Some(_) => noticed.insert(&run.form),
                    None => unnoticed.insert(&run.form),
                };
            }
            let unnoticed: Vec<_> = unnoticed.difference(&noticed).collect();
            assert!(
                unnoticed.is_empty(),
                "effect {index}, {is_missing}: {unnoticed:?}"
            );
        }
    }
}
