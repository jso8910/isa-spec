//! How many clock cycles each instruction takes on one processor.
//!
//! A processor's numbers are not part of its ISA, so they are in a table of their
//! own, in [`Machine::costs`](crate::machine::Machine::costs), and no definition of
//! an instruction mentions them. See `docs/costs.md`.
use std::collections::HashSet;

use crate::{
    evaluator::{EvalError, check_registers, check_width, expect_width},
    instruction_semantics::{
        Effect, Expr, FieldName, OperandRef, RegisterRef, bool_const, constant,
    },
    isa_specification::{ISA, Instruction, InstructionForm},
};

/// The width of every expression that counts cycles.
pub const CYCLES_WIDTH: u16 = 16;

/// The costs of all instructions on one processor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CostTable {
    pub processor: String,
    /// Each name is an instruction of the ISA, or `INSTRUCTION/FORM`, which counts
    /// before the row of its instruction.
    pub rows: Vec<(Vec<String>, Cost)>,
}

/// What an instruction costs. All expressions have [`CYCLES_WIDTH`] bits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cost {
    /// May depend on fields of the instruction, but not on registers.
    pub cycles: Expr,
    pub varying: Option<Varying>,
    /// The whole cost if no effect happens, such as for a branch that is not taken.
    pub without_effect: Option<u16>,
}

/// Cycles on top of [`Cost::cycles`] that depend on values in registers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Varying {
    /// Uses the values before the instruction.
    pub cycles: Expr,
    /// For a comparison that does not know the values. Like [`Cost::cycles`], it
    /// may depend on fields.
    pub typical: Expr,
}

/// A number of cycles, for the expressions of a [`Cost`].
pub fn cycles(count: u16) -> Expr {
    constant(count.into(), CYCLES_WIDTH)
}

impl From<Expr> for Cost {
    fn from(cycles: Expr) -> Self {
        Self {
            cycles,
            varying: None,
            without_effect: None,
        }
    }
}

impl From<u16> for Cost {
    fn from(count: u16) -> Self {
        cycles(count).into()
    }
}

impl Cost {
    pub fn varying(self, cycles: Expr, typical: Expr) -> Self {
        let varying = Some(Varying { cycles, typical });
        Self { varying, ..self }
    }

    pub fn without_effect(self, count: u16) -> Self {
        Self {
            without_effect: Some(count),
            ..self
        }
    }
}

impl CostTable {
    pub fn new(processor: &str) -> Self {
        Self {
            processor: processor.into(),
            rows: vec![],
        }
    }

    pub fn row<T: Into<String>>(
        mut self,
        names: impl IntoIterator<Item = T>,
        cost: impl Into<Cost>,
    ) -> Self {
        let names = names.into_iter().map(Into::into);
        self.rows.push((names.collect(), cost.into()));
        self
    }

    pub(crate) fn find(&self, instruction: &str, form: &str) -> Option<&Cost> {
        let with_form = format!("{instruction}/{form}");
        let named = |name: &str| {
            let mut rows = self.rows.iter();
            rows.find(|(names, _)| names.iter().any(|n| n == name))
        };
        let (_, cost) = named(&with_form).or_else(|| named(instruction))?;
        Some(cost)
    }

    /// Checks that each form has exactly one cost, and that it can be calculated.
    pub(crate) fn check(&self, isa: &ISA) -> Result<(), String> {
        let mut unknown = HashSet::new();
        for name in self.rows.iter().flat_map(|(names, _)| names) {
            if !unknown.insert(name.clone()) {
                return Err(format!("two rows for {name}"));
            }
        }
        for instruction in &isa.instructions {
            unknown.remove(&instruction.name);
            for form in &instruction.forms {
                let name = format!("{}/{}", instruction.name, form.name);
                unknown.remove(&name);
                let cost = self.find(&instruction.name, &form.name);
                let cost = cost.ok_or_else(|| format!("no row for {name}"))?;
                cost.check(isa, instruction, form)
                    .map_err(|problem| format!("the cost of {name} {problem}"))?;
            }
        }
        match unknown.iter().min() {
            Some(name) => Err(format!("a row for {name}, which is not in the ISA")),
            None => Ok(()),
        }
    }
}

impl Cost {
    fn check(
        &self,
        isa: &ISA,
        instruction: &Instruction,
        form: &InstructionForm,
    ) -> Result<(), String> {
        let check = |expr, allow_registers| {
            check_reads(expr, form, allow_registers)?;
            check_shape(expr, isa, form).map_err(|error| format!("is wrong: {error}"))
        };
        check(&self.cycles, false)?;
        if let Some(Varying { cycles, typical }) = &self.varying {
            check(cycles, true)?;
            check(typical, false)?;
        }
        if self.without_effect.is_some() {
            let mut guards = instruction.effects.iter().map(|effect| match effect {
                Effect::WriteRegister { guard, .. } | Effect::WriteMemory { guard, .. } => guard,
            });
            if instruction.effects.is_empty() || guards.any(|guard| *guard == bool_const(true)) {
                return Err(
                    "has a number for when no effect happens, but that depends on nothing".into(),
                );
            }
        }
        Ok(())
    }
}

/// Checks that an expression only uses fields of the form, and registers if they
/// are allowed.
fn check_reads(expr: &Expr, form: &InstructionForm, allow_registers: bool) -> Result<(), String> {
    match expr {
        Expr::ReadMemory { .. } => return Err("reads memory".into()),
        Expr::ReadRegister { .. } if !allow_registers => {
            return Err("reads a register outside of its varying part".into());
        }
        Expr::DerivedValue(name) => return Err(format!("uses the derived value {}", name.0)),
        Expr::Operand(
            OperandRef::ImmediateField(name)
            | OperandRef::RegisterField(RegisterRef::FromField(name)),
        ) if !form
            .fields
            .iter()
            .any(|field| field.name.as_ref() == Some(name)) =>
        {
            return Err(format!("uses the field {name}, which does not exist"));
        }
        _ => {}
    }
    let mut result = Ok(());
    expr.visit_children(|child| {
        if result.is_ok() {
            result = check_reads(child, form, allow_registers);
        }
    });
    result
}

/// Checks all widths, and that the registers exist. The values of the fields do not
/// matter for this.
fn check_shape(expr: &Expr, isa: &ISA, form: &InstructionForm) -> Result<(), EvalError> {
    let expr = with_sample_fields(expr.clone(), isa, form);
    expect_width("cycles", CYCLES_WIDTH, check_width(&expr)?)?;
    check_registers(&expr, isa)
}

/// Replaces each field by a number of its width, and each register by its identifier.
/// For the field of a register, that is one that exists.
fn with_sample_fields(expr: Expr, isa: &ISA, form: &InstructionForm) -> Expr {
    let width = |name: &FieldName| {
        let mut fields = form.fields.iter();
        let field = fields.find(|field| field.name.as_ref() == Some(name));
        field.expect("`check_reads` found it").width() as u16
    };
    match expr {
        Expr::Operand(OperandRef::ImmediateField(name)) => constant(0, width(&name)),
        Expr::Operand(OperandRef::RegisterField(RegisterRef::FromField(name))) => {
            let width = width(&name);
            let mut registers = isa.registers.iter();
            let register = registers.find(|r| u16::from(r.identifier_width) == width);
            constant(register.map_or(0, |r| r.identifier.into()), width)
        }
        Expr::Operand(OperandRef::RegisterField(RegisterRef::Fixed {
            register,
            identifier_width,
        })) => constant(register.0.into(), identifier_width),
        expr => expr.map_children(|child| with_sample_fields(child, isa, form)),
    }
}
