//! Asks Z3 whether a one-bit expression is true in every state.
//!
//! [`Claim::check`] knows nothing about instructions or programs. It shares the
//! translation of expressions with [`Z3EquivalenceManager`], but passes them to
//! the solver as they are, because rewriting them first can take a time that is
//! exponential in their depth.
//!
//! An [`Expr`] is a tree, so a value that is used twice would be there twice. A
//! [`Definition`] gives such a value a name. This keeps an expression small
//! however often and however deep its parts are shared.
//!
//! [`Z3EquivalenceManager`]: crate::semantic_matching::Z3EquivalenceManager
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use thiserror::Error;
use z3::{Config, Model, Params, SatResult, Solver, ast::BV, with_z3_config};

use crate::{
    evaluator::{EvalError, Fault, ReadState, check_width, evaluate_with_endianness, expect_width},
    instruction_semantics::{Expr, constant, read_register},
    machine::Endianness,
    semantic_matching::{BitWord, Z3State, eval_model_bv, fixed_selector},
};

/// A value that later expressions read as if it were a register.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    /// The number and identifier width of the register. No register of the
    /// state can have it.
    pub name: BitWord,
    /// May use only definitions that come earlier.
    pub value: Expr,
}

impl Definition {
    /// An expression for the value. `width` is that of the value.
    pub fn read(name: BitWord, width: u16) -> Expr {
        read_register(constant(name.value, name.width), width)
    }
}

/// The question whether `conclusion` is true in every state in which all
/// `assumptions` are.
///
/// A state has any value in every register, and any byte at every address. An
/// expression must have the same meaning for the evaluator and for Z3. So these
/// are errors:
///
/// - a register that is read with two widths, or addresses of two widths
/// - a selector that depends on the state and has the identifier width of a
///   definition, because it could name that definition
///
/// Rules on alignment are not part of an expression. The caller must state them
/// as claims of their own.
#[derive(Clone, Copy, Debug)]
pub struct Claim<'a> {
    /// The same definition can be there twice, so that those of two lists with a
    /// common part can stand one after the other.
    pub definitions: &'a [Definition],
    pub assumptions: &'a [Expr],
    pub conclusion: &'a Expr,
    /// Byte order of memory reads.
    pub data_endianness: Endianness,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The conclusion is true whenever the assumptions are, and there is a state
    /// in which they are.
    AlwaysTrue,
    /// No state makes all assumptions true. This says nothing about the
    /// conclusion.
    Contradiction,
    /// In this state the assumptions are true and the conclusion is false. The
    /// evaluator has confirmed it.
    Counterexample(Example),
    Unknown(Unknown),
}

/// What the solver could not decide.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum Unknown {
    #[error("it is not decided whether the claim holds: {0}")]
    Conclusion(Reason),
    /// This is not a proof. A contradiction implies everything.
    #[error(
        "the claim follows from its assumptions, but it is not decided whether these \
         contradict each other: {0}"
    )]
    Assumptions(Reason),
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum Reason {
    #[error("the time limit of {0:?} was reached")]
    TimeLimit(Duration),
    #[error("Z3 gave up: {0}")]
    Solver(String),
}

/// Why there is no answer.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ClaimError {
    #[error(transparent)]
    Malformed(#[from] EvalError),
    #[error("{0}")]
    Ambiguous(String),
    /// Z3 and the evaluator give an expression different values. One of them, or
    /// the translation between them, has a mistake.
    #[error("Z3 and the evaluator disagree: {0}")]
    Disagreement(String),
}

/// A state with every register and byte that the expressions of a claim read,
/// also in arms of a `Select` that are not taken. Names of definitions are not
/// in it. [`Defined`] adds them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Example {
    /// Registers by number and identifier width.
    pub registers: HashMap<BitWord, BitWord>,
    pub memory: HashMap<u128, u8>,
}

impl ReadState for Example {
    fn read_register(&self, selector: BitWord) -> Result<BitWord, Fault> {
        self.registers
            .get(&selector)
            .copied()
            .ok_or(Fault::Unmapped)
    }

    fn register_width(&self, selector: BitWord) -> Result<u16, Fault> {
        self.read_register(selector).map(|value| value.width)
    }

    fn read_byte(&self, address: u128) -> Result<u8, Fault> {
        self.memory.get(&address).copied().ok_or(Fault::Unmapped)
    }

    fn check_store(&self, address: u128) -> Result<(), Fault> {
        self.read_byte(address).map(|_| ())
    }
}

/// A state together with the values that definitions have in it.
#[derive(Debug)]
pub struct Defined<'a, S> {
    state: &'a S,
    /// A definition that nothing reads may fail, like an untaken arm.
    values: HashMap<BitWord, Result<BitWord, Fault>>,
}

impl<'a, S: ReadState> Defined<'a, S> {
    /// Calculates each definition once, in their order.
    pub fn new(
        state: &'a S,
        definitions: &[Definition],
        endianness: Endianness,
    ) -> Result<Self, EvalError> {
        let mut defined = Self {
            state,
            values: HashMap::new(),
        };
        for Definition { name, value } in definitions {
            check_width(value)?;
            // What fails now depends on the state.
            let value = evaluate_with_endianness(value, &defined, endianness);
            let value = value.map_err(|error| match error {
                EvalError::Register { fault, .. } | EvalError::Memory { fault, .. } => fault,
                // The register that the state selects has another width.
                _ => Fault::Unmapped,
            });
            defined.values.insert(*name, value);
        }
        Ok(defined)
    }
}

impl<S: ReadState> ReadState for Defined<'_, S> {
    fn read_register(&self, selector: BitWord) -> Result<BitWord, Fault> {
        match self.values.get(&selector) {
            Some(value) => *value,
            None => self.state.read_register(selector),
        }
    }

    fn register_width(&self, selector: BitWord) -> Result<u16, Fault> {
        match self.values.get(&selector) {
            Some(value) => value.map(|value| value.width),
            None => self.state.register_width(selector),
        }
    }

    fn read_byte(&self, address: u128) -> Result<u8, Fault> {
        self.state.read_byte(address)
    }

    fn check_store(&self, address: u128) -> Result<(), Fault> {
        self.state.check_store(address)
    }

    fn check_access(&self, address: u128, bytes: u16) -> Result<(), Fault> {
        self.state.check_access(address, bytes)
    }

    fn unknown_value(&self, selector: BitWord) -> Result<BitWord, Fault> {
        self.state.unknown_value(selector)
    }
}

/// What the solver says about a set of conditions.
enum Satisfied {
    /// By this state.
    Yes(Example),
    No,
    Unknown(Reason),
}

impl Claim<'_> {
    /// Asks Z3, for at most about `limit` in total. Translating the claim counts
    /// too, but is never cut short, and Z3 can take a moment to stop.
    pub fn check(&self, limit: Duration) -> Result<Answer, ClaimError> {
        let deadline = Instant::now().checked_add(limit);
        let inputs = Inputs::new(self)?;
        with_z3_config(&Config::new(), || {
            let state = self.symbolic_state(&inputs);
            let query = Query {
                claim: self,
                inputs: &inputs,
                state: &state,
                limit,
                deadline,
            };
            // A counterexample also shows that the assumptions can hold.
            match query.satisfy(true)? {
                Satisfied::Yes(example) => return Ok(Answer::Counterexample(example)),
                Satisfied::Unknown(reason) => {
                    return Ok(Answer::Unknown(Unknown::Conclusion(reason)));
                }
                Satisfied::No if self.assumptions.is_empty() => return Ok(Answer::AlwaysTrue),
                Satisfied::No => {}
            }
            Ok(match query.satisfy(false)? {
                Satisfied::Yes(_) => Answer::AlwaysTrue,
                Satisfied::No => Answer::Contradiction,
                Satisfied::Unknown(reason) => Answer::Unknown(Unknown::Assumptions(reason)),
            })
        })
    }

    /// Everything that the solver sees, definitions first.
    fn expressions(&self) -> impl Iterator<Item = &Expr> {
        let definitions = self.definitions.iter().map(|definition| &definition.value);
        let conclusion = std::iter::once(self.conclusion);
        definitions.chain(self.assumptions).chain(conclusion)
    }

    fn symbolic_state(&self, inputs: &Inputs) -> Z3State {
        let mut state = Z3State::new(self.data_endianness);
        // Z3 is much faster without arrays. Registers need none if only constants
        // select them, because different constants name different registers.
        for (&selector, &width) in &inputs.fixed {
            if !inputs.computed.contains(&(selector.width, width)) {
                let name = format!("register_{}_{}", selector.width, selector.value);
                let value = BV::new_const(name, width.into());
                state.named.insert((selector, width), value);
            }
        }
        for Definition { name, value } in self.definitions {
            let value = Z3State::lower_expr(value, &state);
            let width = value.get_size() as u16;
            state.named.insert((*name, width), value);
        }
        state
    }
}

/// Which registers and addresses the expressions of a claim use.
#[derive(Default)]
struct Inputs {
    /// The width of each definition so far.
    defined: HashMap<BitWord, u16>,
    /// Identifier widths of all definitions.
    reserved: HashSet<u16>,
    /// The width of each register that a constant selects.
    fixed: HashMap<BitWord, u16>,
    /// Identifier width and width of registers that the state selects.
    computed: HashSet<(u16, u16)>,
    address_width: Option<u16>,
}

impl Inputs {
    /// Fails unless Z3 and the evaluator understand the claim in the same way.
    fn new(claim: &Claim) -> Result<Self, ClaimError> {
        let names = claim.definitions.iter().map(|definition| definition.name);
        let mut inputs = Self {
            reserved: names.map(|name| name.width).collect(),
            ..Self::default()
        };
        let mut values = HashMap::new();
        for Definition { name, value } in claim.definitions {
            if values.insert(name, value) == Some(value) {
                continue;
            }
            let width = check_width(value)?;
            inputs.add(value)?;
            // A read before this was a read of the state.
            if inputs.defined.contains_key(name) || inputs.fixed.contains_key(name) {
                return Err(ClaimError::Ambiguous(format!(
                    "{} has two definitions, or is used before its definition",
                    describe(*name)
                )));
            }
            inputs.defined.insert(*name, width);
        }
        for condition in claim.assumptions.iter().chain([claim.conclusion]) {
            expect_width("claim", 1, check_width(condition)?)?;
            inputs.add(condition)?;
        }
        Ok(inputs)
    }

    fn add(&mut self, expr: &Expr) -> Result<(), ClaimError> {
        match expr {
            Expr::ReadRegister { register, width } => self.add_register(register, *width)?,
            Expr::ReadMemory { address, .. } => {
                let width = check_width(address)?;
                let known = *self.address_width.get_or_insert(width);
                if known != width {
                    return Err(ClaimError::Ambiguous(format!(
                        "addresses have {known} and {width} bits"
                    )));
                }
            }
            _ => {}
        }
        let mut result = Ok(());
        expr.visit_children(|child| {
            if result.is_ok() {
                result = self.add(child);
            }
        });
        result
    }

    fn add_register(&mut self, selector: &Expr, width: u16) -> Result<(), ClaimError> {
        let Some(selector) = fixed_selector(selector) else {
            let selector_width = check_width(selector)?;
            if self.reserved.contains(&selector_width) {
                return Err(ClaimError::Ambiguous(format!(
                    "a {selector_width}-bit register number depends on the state, and could \
                     name a definition"
                )));
            }
            self.computed.insert((selector_width, width));
            return Ok(());
        };
        let known = match self.defined.get(&selector) {
            Some(known) => *known,
            None => *self.fixed.entry(selector).or_insert(width),
        };
        if known != width {
            return Err(ClaimError::Ambiguous(format!(
                "{} has {known} and {width} bits",
                describe(selector)
            )));
        }
        Ok(())
    }
}

fn describe(selector: BitWord) -> String {
    format!(
        "register {} with a {}-bit identifier",
        selector.value, selector.width
    )
}

/// The solver's side of a claim.
struct Query<'q> {
    claim: &'q Claim<'q>,
    inputs: &'q Inputs,
    state: &'q Z3State,
    limit: Duration,
    /// `None` if the limit is too long to be a time.
    deadline: Option<Instant>,
}

impl Query<'_> {
    /// Looks for a state in which the assumptions are true and, if `refuting`,
    /// the conclusion is false.
    fn satisfy(&self, refuting: bool) -> Result<Satisfied, ClaimError> {
        // A new solver each time, since Z3 uses a slower one for later checks.
        let solver = Solver::new();
        for assumption in self.claim.assumptions {
            solver.assert(Z3State::lower_guard(assumption, self.state));
        }
        if refuting {
            solver.assert(Z3State::lower_guard(self.claim.conclusion, self.state).not());
        }
        let left = self.deadline.map_or(Duration::MAX, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        if left.is_zero() {
            return Ok(Satisfied::Unknown(Reason::TimeLimit(self.limit)));
        }
        // Z3 reads its largest number as no limit at all.
        let left = left.as_millis().clamp(1, u128::from(u32::MAX) - 1);
        let mut params = Params::new();
        params.set_u32("timeout", left as u32);
        solver.set_params(&params);
        Ok(match solver.check() {
            SatResult::Unsat => Satisfied::No,
            SatResult::Unknown => Satisfied::Unknown(reason(&solver, self.limit)),
            SatResult::Sat => {
                let model = solver.get_model().expect("Z3 keeps the model it found");
                let example = self.example(&model)?;
                self.replay(&example, refuting)?;
                Satisfied::Yes(example)
            }
        })
    }

    fn example(&self, model: &Model) -> Result<Example, ClaimError> {
        let mut example = Example::default();
        for expr in self.claim.expressions() {
            self.add_inputs(expr, model, &mut example)?;
        }
        Ok(example)
    }

    /// Adds every register and byte that `expr` reads.
    fn add_inputs(
        &self,
        expr: &Expr,
        model: &Model,
        example: &mut Example,
    ) -> Result<(), ClaimError> {
        let no_value = || ClaimError::Disagreement(format!("Z3 has no value for {expr:?}"));
        let is_definition = |register: &Expr| {
            fixed_selector(register).is_some_and(|name| self.inputs.defined.contains_key(&name))
        };
        match expr {
            Expr::ReadRegister { register, .. } if is_definition(register) => {}
            Expr::ReadRegister { register, .. } => {
                let value = |expr| eval_model_bv(model, &Z3State::lower_expr(expr, self.state));
                let selector = value(register).ok_or_else(no_value)?;
                let value = value(expr).ok_or_else(no_value)?;
                let known = *example.registers.entry(selector).or_insert(value);
                // Z3 has a separate array for each width.
                if known.width != value.width {
                    return Err(ClaimError::Ambiguous(format!(
                        "a register number that depends on the state can name {}, which has {} \
                         and {} bits",
                        describe(selector),
                        known.width,
                        value.width
                    )));
                }
            }
            Expr::ReadMemory { address, width } => {
                let address = Z3State::lower_expr(address, self.state);
                for byte in self.state.model_bytes(model, &address, *width) {
                    let (address, value) = byte.ok_or_else(no_value)?;
                    example.memory.insert(address.value, value.value as u8);
                }
            }
            _ => {}
        }
        let mut result = Ok(());
        expr.visit_children(|child| {
            if result.is_ok() {
                result = self.add_inputs(child, model, example);
            }
        });
        result
    }

    /// Fails unless the evaluator gives every condition the value that Z3 does.
    fn replay(&self, example: &Example, refuting: bool) -> Result<(), ClaimError> {
        let endianness = self.claim.data_endianness;
        let disagreement = |what: String| {
            let error = format!("{what} in {example:?}");
            ClaimError::Disagreement(error)
        };
        let defined = Defined::new(example, self.claim.definitions, endianness)
            .map_err(|error| disagreement(error.to_string()))?;
        let conclusion = refuting.then_some((self.claim.conclusion, false));
        let assumptions = self.claim.assumptions.iter().map(|expr| (expr, true));
        for (expr, expected) in assumptions.chain(conclusion) {
            let value = evaluate_with_endianness(expr, &defined, endianness)
                .map_err(|error| disagreement(error.to_string()))?;
            if value != BitWord::bool(expected) {
                return Err(disagreement(format!("{expr:?} is {}", value.value)));
            }
        }
        Ok(())
    }
}

/// Why the solver has no answer after a check with this limit.
fn reason(solver: &Solver, limit: Duration) -> Reason {
    let reason = solver.get_reason_unknown().unwrap_or_default();
    // Nothing but the time limit cancels a query.
    match reason.as_str() {
        "timeout" | "canceled" => Reason::TimeLimit(limit),
        _ => Reason::Solver(reason),
    }
}

#[cfg(test)]
mod tests {
    use rand::{RngExt, SeedableRng, rngs::StdRng, seq::IndexedRandom};

    use super::*;
    use crate::{
        instruction_semantics::*,
        semantic_matching::{bit_mask, tests::operator_cases},
    };

    const LIMIT: Duration = Duration::from_secs(20);
    const ORDERS: [Endianness; 2] = [Endianness::Little, Endianness::Big];

    fn claim<'a>(assumptions: &'a [Expr], conclusion: &'a Expr) -> Claim<'a> {
        Claim {
            definitions: &[],
            assumptions,
            conclusion,
            data_endianness: Endianness::Little,
        }
    }

    fn check(assumptions: &[Expr], conclusion: &Expr) -> Answer {
        claim(assumptions, conclusion).check(LIMIT).unwrap()
    }

    /// Checks a claim that is false, and that the evaluator agrees.
    fn refute(claim: &Claim) -> Example {
        let answer = claim.check(LIMIT).unwrap();
        let Answer::Counterexample(example) = answer else {
            panic!("{answer:?} for {claim:?}");
        };
        let order = claim.data_endianness;
        let defined = Defined::new(&example, claim.definitions, order).unwrap();
        let value = |expr| evaluate_with_endianness(expr, &defined, order).unwrap();
        for assumption in claim.assumptions {
            assert_eq!(value(assumption), BitWord::bool(true), "{assumption:?}");
        }
        assert_eq!(value(claim.conclusion), BitWord::bool(false));
        example
    }

    fn register(number: u128, width: u16) -> Expr {
        read_register(constant(number, 8), width)
    }

    /// A multiplication of two unknown factors, which is slow to invert.
    fn product_is(product: u128) -> Expr {
        let [a, b] = [0, 1].map(|number| zero_extend(register(number, 32), 64));
        equal(mul(a, b), constant(product, 64))
    }

    /// Z3 calculates with unknown registers here, which only the assumptions
    /// fix. So nothing is folded before it sees the operator.
    #[test]
    fn every_operator_has_one_value_and_a_counterexample_for_others() {
        let mut rng = StdRng::seed_from_u64(1);
        let mut compared = 0;
        for width in [1, 2, 7, 8, 32, 64, 127, 128] {
            let mask = bit_mask(width);
            let small = u128::from(width) & mask;
            let pairs = [
                (rng.random(), rng.random()),
                (rng.random(), small / 2),
                (1 << (width - 1), mask),
                (rng.random(), 0),
            ];
            for (a, b) in pairs {
                let [a, b] = [a, b].map(|value: u128| BitWord::new(value, width));
                let flag = BitWord::bool(rng.random());
                let inputs = [a, b, flag];
                let read = |number: usize| register(number as u128, inputs[number].width);
                let assumptions = [0, 1, 2].map(|number| {
                    let BitWord { value, width } = inputs[number];
                    equal(read(number), constant(value, width))
                });
                let state = Example {
                    registers: (0..)
                        .zip(inputs)
                        .map(|(number, value)| (BitWord::new(number, 8), value))
                        .collect(),
                    memory: HashMap::new(),
                };
                for expr in operator_cases(&read(0), &read(1), &read(2), width) {
                    let value = evaluate_with_endianness(&expr, &state, Endianness::Little);
                    let value = value.unwrap();
                    compared += 1;
                    let right = equal(expr.clone(), constant(value.value, value.width));
                    assert_eq!(check(&assumptions, &right), Answer::AlwaysTrue, "{expr:?}");
                    let wrong = not_expr(right.clone());
                    assert_eq!(refute(&claim(&assumptions, &wrong)), state);
                    // With unknown operands, wide divisions are slow.
                    if width > 32 {
                        continue;
                    }
                    // The registers that the operator reads, and no others.
                    let example = refute(&claim(&[], &wrong));
                    let mut read = HashSet::new();
                    visit(&expr, &mut |part| {
                        if let Expr::ReadRegister { register, .. } = part {
                            read.extend(fixed_selector(register));
                        }
                    });
                    assert_eq!(
                        example.registers.keys().copied().collect::<HashSet<_>>(),
                        read
                    );
                }
            }
        }
        assert!(compared > 800, "only {compared} operators");
    }

    fn visit(expr: &Expr, found: &mut impl FnMut(&Expr)) {
        found(expr);
        expr.visit_children(|child| visit(child, found));
    }

    /// Answers must agree with trying every state, for random claims about
    /// three 2-bit registers, one of which the state selects.
    #[test]
    fn answers_agree_with_all_states() {
        let mut rng = StdRng::seed_from_u64(2);
        let mut seen = [0; 3];
        for _ in 0..600 {
            let mut condition = |depth| equal(random(&mut rng, depth), random(&mut rng, 1));
            let conclusion = condition(3);
            let assumptions = [condition(1), condition(2)];
            let mut possible = false;
            let mut holds = true;
            for state in 0..64u128 {
                let registers = (0..3).map(|number| {
                    let value = BitWord::new(state >> (2 * number), 2);
                    (BitWord::new(number, 2), value)
                });
                let state = Example {
                    // The fourth one is always 1.
                    registers: registers
                        .chain([(BitWord::new(3, 2), BitWord::new(1, 2))])
                        .collect(),
                    memory: HashMap::new(),
                };
                let value = |expr: &Expr| {
                    let value = evaluate_with_endianness(expr, &state, Endianness::Little);
                    value.unwrap().value == 1
                };
                if assumptions.iter().all(value) {
                    possible = true;
                    holds &= value(&conclusion);
                }
            }
            let fourth = equal(read_register(constant(3, 2), 2), constant(1, 2));
            let assumptions = [&assumptions[..], &[fourth]].concat();
            let question = claim(&assumptions, &conclusion);
            match (possible, holds) {
                (true, false) => {
                    refute(&question);
                    seen[0] += 1;
                }
                (true, true) => {
                    assert_eq!(question.check(LIMIT), Ok(Answer::AlwaysTrue));
                    seen[1] += 1;
                }
                (false, _) => {
                    assert_eq!(question.check(LIMIT), Ok(Answer::Contradiction));
                    seen[2] += 1;
                }
            }
        }
        assert!(seen.iter().all(|count| *count > 20), "{seen:?}");
    }

    /// A 2-bit expression with `depth` levels of operators.
    fn random(rng: &mut StdRng, depth: usize) -> Expr {
        let number = constant(rng.random_range(0..4), 2);
        if depth == 0 {
            let selector = match rng.random_range(0..4) {
                0 => return number,
                1 => read_register(constant(0, 2), 2),
                _ => number,
            };
            return read_register(selector, 2);
        }
        let [a, b, flag] = [(); 3].map(|()| random(rng, depth - 1));
        let cases = operator_cases(&a, &b, &extract(flag, 0, 0), 2);
        let expr = cases.choose(rng).unwrap().clone();
        match expr.expr_width().unwrap() {
            2 => expr,
            1 => zero_extend(expr, 2),
            _ => extract(expr, 1, 0),
        }
    }

    #[test]
    fn a_load_has_its_bytes_in_the_right_order() {
        for (order, wrong_order) in [(ORDERS[0], ORDERS[1]), (ORDERS[1], ORDERS[0])] {
            for (address_width, bytes) in [(8, 2), (8, 4), (32, 4), (32, 8), (64, 16)] {
                let address = register(0, address_width);
                let load = read_memory(address.clone(), 8 * bytes);
                let bytes_in = |order: Endianness| {
                    concat((0..usize::from(bytes)).rev().map(|position| {
                        let offset = order.byte_position(position, bytes.into());
                        let offset = constant(offset as u128, address_width);
                        read_memory(add(address.clone(), offset), 8)
                    }))
                };
                let right = equal(load.clone(), bytes_in(order));
                let wrong = equal(load, bytes_in(wrong_order));
                let ask = |conclusion| Claim {
                    data_endianness: order,
                    ..claim(&[], conclusion)
                };
                assert_eq!(ask(&right).check(LIMIT), Ok(Answer::AlwaysTrue));
                let example = refute(&ask(&wrong));
                assert_eq!(example.memory.len(), usize::from(bytes));
            }
        }
    }

    /// Loads that overlap in part, and one that wraps around to address 0.
    #[test]
    fn loads_share_their_bytes() {
        for order in ORDERS {
            let [a, b] = [0, 1].map(|number| register(number, 32));
            let distance = |bytes| equal(b.clone(), add(a.clone(), constant(bytes, 32)));
            let last = equal(a.clone(), constant(0xffff_fffe, 32));
            let [first, second] = [&a, &b].map(|address| read_memory(address.clone(), 32));
            let (high, low) = (|e| extract(e, 31, 16), |e| extract(e, 15, 0));
            let (second_half, first_half) = match order {
                Endianness::Little => (high(first.clone()), low(second.clone())),
                Endianness::Big => (low(first.clone()), high(second.clone())),
            };
            let shared = equal(second_half, first_half);
            let ask = |assumptions, conclusion| Claim {
                data_endianness: order,
                ..claim(assumptions, conclusion)
            };
            let assumptions = [distance(2), last];
            let answer = ask(&assumptions, &shared).check(LIMIT);
            assert_eq!(answer, Ok(Answer::AlwaysTrue));
            let equal_loads = equal(first, second);
            let example = refute(&ask(&assumptions, &equal_loads));
            let addresses: HashSet<_> = example.memory.keys().copied().collect();
            let expected = [0xffff_fffe, 0xffff_ffff, 0, 1, 2, 3];
            assert_eq!(addresses, HashSet::from(expected));
            let closer = [distance(1)];
            refute(&ask(&closer, &shared));
        }
    }

    /// The state selects a register, which is the same as another one or not.
    #[test]
    fn a_computed_selector_can_name_any_register() {
        let [a, b] = [0, 1].map(|number| read_register(constant(number, 5), 4));
        let [first, second] = [&a, &b].map(|number| read_register(number.clone(), 32));
        let same = equal(first, second);
        assert_eq!(check(&[equal(a.clone(), b)], &same), Answer::AlwaysTrue);
        let example = refute(&claim(&[], &same));
        assert_eq!(example.registers.len(), 4);
        // One of them is the register that a constant names.
        let third = equal(a.clone(), constant(3, 4));
        let named = equal(read_register(a, 32), read_register(constant(3, 4), 32));
        assert_eq!(check(&[third], &named), Answer::AlwaysTrue);
        refute(&claim(&[], &named));
    }

    #[test]
    fn a_contradiction_is_never_a_proof() {
        let a = || register(0, 32);
        let is = |value| equal(a(), constant(value, 32));
        let read = |value| equal(read_memory(a(), 8), constant(value, 8));
        let contradictions = [
            vec![bool_const(false)],
            vec![is(1), is(2)],
            vec![read(1), read(2)],
            vec![unsigned_less_than(a(), constant(0, 32))],
        ];
        for assumptions in contradictions {
            for conclusion in [
                bool_const(true),
                bool_const(false),
                is(1),
                assumptions[0].clone(),
            ] {
                assert_eq!(check(&assumptions, &conclusion), Answer::Contradiction);
            }
        }
        assert_eq!(check(&[is(1)], &is(1)), Answer::AlwaysTrue);
        assert_eq!(check(&[], &bool_const(true)), Answer::AlwaysTrue);
        assert_eq!(refute(&claim(&[], &bool_const(false))), Example::default());
    }

    #[test]
    fn the_time_limit_is_a_reason_and_not_an_answer() {
        let limit = Duration::from_millis(50);
        let hard = not_expr(product_is(2_147_483_647 * 2_147_483_629));
        let started = Instant::now();
        let answer = claim(&[], &hard).check(limit).unwrap();
        let expected = Unknown::Conclusion(Reason::TimeLimit(limit));
        assert_eq!(answer, Answer::Unknown(expected));
        assert!(started.elapsed() < LIMIT);
        let easy = bool_const(true);
        let answer = claim(&[], &easy).check(Duration::ZERO).unwrap();
        let expected = Unknown::Conclusion(Reason::TimeLimit(Duration::ZERO));
        assert_eq!(answer, Answer::Unknown(expected));
        // Longer than any time that the computer can count.
        assert_eq!(
            claim(&[], &easy).check(Duration::MAX),
            Ok(Answer::AlwaysTrue)
        );
    }

    /// The conclusion follows at once, but only because it is assumed, and
    /// whether that is possible is hard to find out.
    #[test]
    fn an_undecided_contradiction_is_not_a_proof() {
        let limit = Duration::from_secs(2);
        let one = || constant(1, 32);
        let mut assumptions = vec![product_is(0x7fff_ffff_ffff_ffe7)];
        assumptions.extend([0, 1].map(|number| unsigned_less_than(one(), register(number, 32))));
        let conclusion = assumptions[0].clone();
        let answer = claim(&assumptions, &conclusion).check(limit).unwrap();
        let expected = Unknown::Assumptions(Reason::TimeLimit(limit));
        assert_eq!(answer, Answer::Unknown(expected.clone()));
        assert!(expected.to_string().contains("contradict each other"));
    }

    /// Without names, the last value would have 3^10,000 parts.
    #[test]
    fn deep_expressions_with_shared_parts_stay_cheap() {
        const DEPTH: u128 = 10_000;
        let first = register(0, 32);
        let name = |index| BitWord::new(index, 40);
        let mut definitions = vec![];
        let mut last = first.clone();
        for index in 0..DEPTH {
            let twice = add(last.clone(), last.clone());
            let value = select(
                equal(last.clone(), first.clone()),
                sub(twice, last),
                constant(index, 32),
            );
            last = Definition::read(name(index), 32);
            definitions.push(Definition {
                name: name(index),
                value,
            });
        }
        let ask = |conclusion| Claim {
            definitions: &definitions,
            ..claim(&[], conclusion)
        };
        let same = equal(last.clone(), first.clone());
        assert_eq!(ask(&same).check(LIMIT), Ok(Answer::AlwaysTrue));
        let small = unsigned_less_than(last, constant(77, 32));
        assert_eq!(refute(&ask(&small)).registers.len(), 1);
    }

    /// The solver must not take a definition for a register of the state, or
    /// two registers for one.
    #[test]
    fn ambiguous_claims_are_errors() {
        let name = |number| BitWord::new(number, 9);
        let define = |number, value| Definition {
            name: name(number),
            value,
        };
        let use_of = |number| Definition::read(name(number), 1);
        let one = bool_const(true);
        let selected = read_register(register(0, 9), 1);
        let is_error = |definitions: &[Definition], conclusion: &Expr, message: &str| {
            let question = Claim {
                definitions,
                ..claim(&[], conclusion)
            };
            match question.check(LIMIT) {
                Err(ClaimError::Ambiguous(error)) if error.contains(message) => {}
                answer => panic!("{answer:?} instead of {message}"),
            }
        };
        let other = [define(0, one.clone()), define(0, bool_const(false))];
        is_error(&other, &one, "has two definitions");
        let early = [define(0, use_of(1)), define(1, one.clone())];
        is_error(&early, &use_of(0), "before its definition");
        is_error(&[define(0, use_of(0))], &use_of(0), "before its definition");
        is_error(
            &[define(0, one.clone())],
            &selected,
            "could name a definition",
        );
        let wide = equal(Definition::read(name(0), 2), constant(1, 2));
        is_error(&[define(0, one.clone())], &wide, "has 1 and 2 bits");
        let two_widths = equal(register(0, 1), extract(register(0, 2), 0, 0));
        is_error(&[], &two_widths, "has 1 and 2 bits");
        let two_memories = [32, 64].map(|width| read_memory(register(width.into(), width), 8));
        let [a, b] = two_memories;
        is_error(&[], &equal(a, b), "addresses have 32 and 64 bits");
        // In some states these are one register, which cannot have two widths.
        let wider = read_register(constant(3, 9), 32);
        let clash = and_expr(
            equal(register(0, 9), constant(3, 9)),
            equal(zero_extend(selected, 32), wider),
        );
        is_error(&[], &not_expr(clash), "can name register 3");
    }

    /// As in the definitions of two sequences that begin in the same way.
    #[test]
    fn a_definition_can_be_repeated() {
        let define = |number, value| Definition {
            name: BitWord::new(number, 9),
            value,
        };
        let read = |number| Definition::read(BitWord::new(number, 9), 32);
        let shared = define(0, add(register(0, 32), register(1, 32)));
        let definitions = [
            shared.clone(),
            define(1, add(read(0), constant(1, 32))),
            shared,
            define(2, sub(read(0), constant(1, 32))),
        ];
        let ask = |conclusion| Claim {
            definitions: &definitions,
            ..claim(&[], conclusion)
        };
        let right = equal(sub(read(1), read(2)), constant(2, 32));
        assert_eq!(ask(&right).check(LIMIT), Ok(Answer::AlwaysTrue));
        refute(&ask(&equal(read(1), read(2))));
    }

    #[test]
    fn malformed_claims_are_errors() {
        let word = register(0, 32);
        let malformed = [
            word.clone(),
            equal(word.clone(), constant(0, 8)),
            immediate_field("imm"),
            read_memory(word.clone(), 1),
        ];
        for expr in malformed {
            for (assumptions, conclusion) in [
                (vec![], expr.clone()),
                (vec![expr.clone()], bool_const(true)),
            ] {
                let answer = claim(&assumptions, &conclusion).check(LIMIT);
                let malformed = matches!(answer, Err(ClaimError::Malformed(_)));
                assert!(malformed, "{answer:?} for {expr:?}");
            }
        }
    }

    /// A wrong example, as a mistake in the translation would give.
    #[test]
    fn the_replay_finds_a_wrong_example() {
        let is = |number, value| equal(register(number, 32), constant(value, 32));
        let (assumptions, conclusion) = ([is(0, 1)], is(1, 2));
        let claim = claim(&assumptions, &conclusion);
        let query = Query {
            claim: &claim,
            inputs: &Inputs::default(),
            state: &Z3State::new(Endianness::Little),
            limit: LIMIT,
            deadline: None,
        };
        let example = |a, b| {
            let register = |number, value| (BitWord::new(number, 8), BitWord::new(value, 32));
            Example {
                registers: HashMap::from([register(0, a), register(1, b)]),
                memory: HashMap::new(),
            }
        };
        assert_eq!(query.replay(&example(1, 3), true), Ok(()));
        assert_eq!(query.replay(&example(1, 2), false), Ok(()));
        for (wrong, refuting) in [
            (example(1, 2), true),
            (example(0, 3), true),
            (example(0, 2), false),
            (Example::default(), true),
        ] {
            let answer = query.replay(&wrong, refuting);
            let found = matches!(answer, Err(ClaimError::Disagreement(_)));
            assert!(found, "{answer:?} for {wrong:?}");
        }
    }

    /// A translation with the wrong byte order gives a wrong example, which every
    /// query must notice, also the one about the assumptions alone.
    #[test]
    fn every_query_replays_its_example() {
        let load = read_memory(constant(0, 32), 16);
        let is_1 = equal(load.clone(), constant(1, 16));
        let is_256 = equal(load, constant(256, 16));
        let assumptions = [is_1];
        let little = claim(&assumptions, &is_256);
        let big = Claim {
            data_endianness: Endianness::Big,
            ..little
        };
        with_z3_config(&Config::new(), || {
            let inputs = Inputs::new(&little).unwrap();
            for (translated, is_right) in [(little, true), (big, false)] {
                let query = Query {
                    claim: &little,
                    inputs: &inputs,
                    state: &translated.symbolic_state(&inputs),
                    limit: LIMIT,
                    deadline: None,
                };
                for refuting in [true, false] {
                    match query.satisfy(refuting) {
                        Ok(Satisfied::Yes(_)) => assert!(is_right),
                        Err(ClaimError::Disagreement(_)) => assert!(!is_right),
                        _ => panic!("there is such a state"),
                    }
                }
            }
        });
    }

    /// The limit is for all queries of a claim together.
    #[test]
    fn no_query_starts_after_the_time_limit() {
        let easy = bool_const(true);
        let claim = claim(&[], &easy);
        with_z3_config(&Config::new(), || {
            let query = Query {
                claim: &claim,
                inputs: &Inputs::default(),
                state: &Z3State::new(Endianness::Little),
                limit: LIMIT,
                deadline: Some(Instant::now()),
            };
            let Satisfied::Unknown(reason) = query.satisfy(false).unwrap() else {
                panic!("there is no time left");
            };
            assert_eq!(reason, Reason::TimeLimit(LIMIT));
        });
    }

    /// Another limit of Z3, on its work and not on its time.
    #[test]
    fn only_time_is_reported_as_a_time_limit() {
        with_z3_config(&Config::new(), || {
            for (parameter, value) in [("rlimit", 1000), ("timeout", 20)] {
                let solver = Solver::new();
                let mut params = Params::new();
                params.set_u32(parameter, value);
                solver.set_params(&params);
                let hard = product_is(2_147_483_647 * 2_147_483_629);
                let state = Z3State::new(Endianness::Little);
                solver.assert(Z3State::lower_guard(&hard, &state));
                assert_eq!(solver.check(), SatResult::Unknown);
                let is_time = reason(&solver, LIMIT) == Reason::TimeLimit(LIMIT);
                assert_eq!(is_time, parameter == "timeout", "{parameter}");
            }
        });
    }

    /// Only a read that happens can fail.
    #[test]
    fn definitions_fail_when_they_are_read() {
        let definition = |number, value| Definition {
            name: BitWord::new(number, 9),
            value,
        };
        let state = Example {
            registers: HashMap::from([
                (BitWord::new(0, 8), BitWord::bool(true)),
                (BitWord::new(1, 8), BitWord::new(0, 8)),
            ]),
            memory: HashMap::new(),
        };
        let definitions = [
            definition(0, register(0, 1)),
            definition(1, read_memory(constant(0, 32), 8)),
            // The register has one bit.
            definition(2, read_register(register(1, 8), 8)),
        ];
        let defined = Defined::new(&state, &definitions, Endianness::Little).unwrap();
        let [first, second, third] = [(0, 1), (1, 8), (2, 8)]
            .map(|(number, width)| Definition::read(BitWord::new(number, 9), width));
        let value = |expr| evaluate_with_endianness(&expr, &defined, Endianness::Little);
        for failing in [second, third] {
            let taken = select(first.clone(), constant(7, 8), failing.clone());
            assert_eq!(value(taken), Ok(BitWord::new(7, 8)));
            assert!(value(failing).is_err());
        }
        let malformed = definition(0, add(register(0, 1), constant(0, 8)));
        assert!(Defined::new(&state, &[malformed], Endianness::Little).is_err());
    }
}
