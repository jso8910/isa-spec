//! Assembly syntax.
//!
//! One [`AsmForm`] is one instruction as an assembler sees it: a mnemonic with
//! a fixed operand list. A grouped [`Instruction`] is split by fixing fields,
//! for example an opcode field, to one value per form.
//!
//! Operand layouts are stated here, not derived, so that a consumer can check
//! them against the instruction's effects.
//!
//! [`Syntax::resolve`] checks a table against its ISA. The [`ResolvedSyntax`]
//! it returns encodes, decodes and prints instructions, and gives generators
//! the bit layout of every operand.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    slice::from_ref,
};

use crate::{
    bit::{Bit, BitPattern, common_pattern, show},
    instruction_semantics::{
        Effect, Expr, FieldName, OperandRef, RegisterRef, immediate_field, register_field,
    },
    isa_specification::{DecodeIndex, ISA, Instruction, InstructionField, InstructionForm},
    machine::word_to_bits,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Syntax {
    /// Starts a comment that runs to the end of the line.
    pub comment: String,
    /// Written before every register name, such as `%`.
    pub register_prefix: String,
    /// Written before every immediate, such as `#`.
    pub immediate_prefix: String,
    pub forms: Vec<AsmForm>,
    /// The first preferred alias that applies is printed.
    pub aliases: Vec<Alias>,
    pub gaps: Vec<Gap>,
}

/// Encodings that the ISA allows and assembly deliberately cannot write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub instruction: String,
    pub form: String,
    /// Restricts the gap to some values. `x` matches either bit.
    pub fixed: Vec<(FieldName, BitPattern)>,
    /// Encodings with one of these values are not in the gap.
    pub except: Vec<(FieldName, BitPattern)>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsmForm {
    /// Unique upper-case name, such as `ADDI`.
    pub name: String,
    /// The instruction and form in the ISA that this one specializes.
    pub instruction: String,
    pub form: String,
    /// Fields that select this form, each with one value. A named field with
    /// free bits that is neither fixed nor used by an operand is an error.
    pub fixed: Vec<(FieldName, BitPattern)>,
    /// Encodings with one of these values belong to another form or to a gap,
    /// because their text would mean something else. `x` matches either bit.
    pub except: Vec<(FieldName, BitPattern)>,
    /// Text with `$name` or `${name}` for each operand, such as
    /// `lw $rd, $offset($base)`. `$$` is a dollar sign.
    pub text: String,
    pub operands: Vec<Operand>,
    /// What the instruction does that the ISA does not describe, as the end of
    /// a sentence that starts with "it", such as "locks the memory bus". Tools
    /// show it wherever they refuse the instruction because of this effect.
    pub side_effects: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operand {
    pub name: String,
    /// The value is the concatenation of these fields, most significant first,
    /// followed by `low_zeros` zero bits, or ones for `OnesElsewhere`.
    pub fields: Vec<FieldName>,
    pub low_zeros: u8,
    pub kind: OperandKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperandKind {
    /// A register number. Its fields must be register fields of the ISA.
    Register,
    /// A number, printed after the low zeros are included.
    Immediate { signed: bool },
    /// An unsigned 32-bit number with ones in every bit outside the fields.
    OnesElsewhere,
    /// A signed distance from the instruction's own address plus `offset`.
    /// Assembly shows the target, usually a label. The operand's value is the
    /// whole distance from the instruction to the target, so it includes
    /// `offset`.
    PcRelative { offset: i32 },
    /// The first field is a sign: 1 adds the rest and 0 subtracts it. The
    /// value that subtracts zero is [`NEGATIVE_ZERO`].
    SignMagnitude,
    /// The first field times `step` is a right rotation of the rest within 32
    /// bits. Assembly shows the rotated value, as a signed 32-bit number if
    /// `signed`, and always means the smallest rotation that gives it. Larger
    /// ones are not encodings of this operand. See `ExplicitRotation`.
    Rotated { step: u8, signed: bool },
    /// The encodings that `Rotated` leaves out. Assembly shows two numbers,
    /// the unrotated value and the rotation in bits. The operand's value is
    /// the unscaled fields, because the rotated number does not identify them.
    ExplicitRotation { step: u8 },
    /// Bit N selects register N. Printed as names separated by commas. Any
    /// brackets belong in the form's text.
    RegisterList,
    /// Each encoded value has its own text, such as a condition code. Text may
    /// be empty. Other values are not valid.
    Names(Vec<(u32, String)>),
}

/// Another spelling of a form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias {
    pub text: String,
    /// Name of an [`AsmForm`].
    pub target: String,
    /// One value for each operand of the target, in order. A name used twice
    /// requires equal values.
    pub operands: Vec<AliasOperand>,
    /// Print this spelling when it applies.
    pub preferred: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AliasOperand {
    /// The operand with this name in the alias's own text.
    Named(String),
    /// Like `Named`, for a register list. The alias applies only if the list
    /// has at least two registers.
    Several(String),
    /// A fixed value, or a register number.
    Value(i64),
}

/// A [`OperandKind::SignMagnitude`] operand that subtracts zero. It prints as
/// `-0`, because its encoding differs from that of plain zero.
pub const NEGATIVE_ZERO: i64 = i64::MIN;

fn field_value(field: &str, value: &str) -> (FieldName, BitPattern) {
    (field.into(), BitPattern::parse(value))
}

impl Gap {
    /// `(instruction, form)` names the ISA encoding.
    pub fn new((instruction, form): (&str, &str), reason: &str) -> Self {
        Self {
            instruction: instruction.into(),
            form: form.into(),
            fixed: vec![],
            except: vec![],
            reason: reason.into(),
        }
    }

    pub fn fix(mut self, field: &str, value: &str) -> Self {
        self.fixed.push(field_value(field, value));
        self
    }

    pub fn except(mut self, field: &str, value: &str) -> Self {
        self.except.push(field_value(field, value));
        self
    }
}

impl AsmForm {
    pub fn new(
        name: impl Into<String>,
        (instruction, form): (&str, &str),
        text: impl Into<String>,
        operands: impl IntoIterator<Item = Operand>,
    ) -> Self {
        Self {
            name: name.into(),
            instruction: instruction.into(),
            form: form.into(),
            fixed: vec![],
            except: vec![],
            text: text.into(),
            operands: operands.into_iter().collect(),
            side_effects: None,
        }
    }

    pub fn fix(mut self, field: &str, value: &str) -> Self {
        self.fixed.push((field.into(), BitPattern::parse(value)));
        self
    }

    pub fn except(mut self, field: &str, value: &str) -> Self {
        self.except.push(field_value(field, value));
        self
    }

    /// See [`Self::side_effects`](#structfield.side_effects).
    pub fn side_effects(mut self, effect: &str) -> Self {
        self.side_effects = Some(effect.into());
        self
    }
}

impl Operand {
    pub fn new<'a>(
        name: &str,
        kind: OperandKind,
        fields: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self {
            name: name.into(),
            fields: fields.into_iter().map(Into::into).collect(),
            low_zeros: 0,
            kind,
        }
    }

    /// A register operand named after its field.
    pub fn register(field: &str) -> Self {
        Self::new(field, OperandKind::Register, [field])
    }

    pub fn immediate<'a>(
        name: &str,
        signed: bool,
        fields: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self::new(name, OperandKind::Immediate { signed }, fields)
    }

    pub fn low_zeros(mut self, count: u8) -> Self {
        self.low_zeros = count;
        self
    }
}

impl Alias {
    /// `operands` lists names and numbers separated by spaces, one for each
    /// operand of the target, such as `rd rs 0`. A name followed by `+` is
    /// [`AliasOperand::Several`].
    pub fn new(text: &str, target: &str, operands: &str) -> Self {
        let operand = |word: &str| match (word.parse(), word.strip_suffix('+')) {
            (Ok(value), _) => AliasOperand::Value(value),
            (_, Some(list)) => AliasOperand::Several(list.into()),
            _ => AliasOperand::Named(word.into()),
        };
        Self {
            text: text.into(),
            target: target.into(),
            operands: operands.split_whitespace().map(operand).collect(),
            preferred: false,
        }
    }

    pub fn preferred(mut self) -> Self {
        self.preferred = true;
        self
    }
}

/// A [`Syntax`] that passed every check against its ISA.
#[derive(Clone, Debug)]
pub struct ResolvedSyntax<'a> {
    pub syntax: &'a Syntax,
    /// In the order of [`Syntax::forms`].
    pub forms: Vec<ResolvedForm<'a>>,
    /// In the order of [`Syntax::aliases`].
    pub aliases: Vec<ResolvedAlias<'a>>,
    decoder: DecodeIndex<'a>,
}

#[derive(Clone, Debug)]
pub struct ResolvedForm<'a> {
    pub form: &'a AsmForm,
    pub instruction: &'a Instruction,
    pub encoding: &'a InstructionForm,
    /// Indexes in [`Token::Operand`] refer to `operands`.
    pub text: Vec<Token>,
    pub operands: Vec<ResolvedOperand<'a>>,
    /// Constant and fixed bits, most significant first. Operand bits are `x`.
    pub pattern: BitPattern,
    /// See [`Self::incomplete_patterns`].
    incomplete: Vec<BitPattern>,
    /// Pairs of operands that must not be equal, as indexes in `operands`, the
    /// lower one first. Both are registers, and equal bits mean the same one.
    pub distinct: Vec<[usize; 2]>,
    /// What the table alone selects. The ISA allows only a part of it. This has far
    /// fewer patterns, so comparing it first is faster.
    selection: Vec<BitPattern>,
}

#[derive(Clone, Debug)]
pub struct ResolvedOperand<'a> {
    pub operand: &'a Operand,
    /// Where each bit of the raw value is in the instruction, both counted
    /// from the least significant bit. `low_zeros` bits are not stored, so
    /// they are not in the raw value.
    pub bits: Vec<usize>,
    /// Width of the first field, which `SignMagnitude` and the rotations treat
    /// apart from the rest.
    pub first_width: usize,
}

#[derive(Clone, Debug)]
pub struct ResolvedAlias<'a> {
    pub alias: &'a Alias,
    /// Index of the target in [`ResolvedSyntax::forms`].
    pub target: usize,
    /// Indexes in [`Token::Operand`] refer to the target's operands.
    pub text: Vec<Token>,
}

/// A piece of assembly text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Literal(String),
    Operand(usize),
}

/// One instruction, as a form and its operand values.
///
/// A value is what assembly shows: a register number, a number after scaling
/// and rotation, the distance to a branch target, a mask of registers, or the
/// encoded value of a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsmInstruction {
    /// Index in [`ResolvedSyntax::forms`].
    pub form: usize,
    pub operands: Vec<i64>,
}

/// Text that the syntax table cannot supply.
pub struct OperandNames<'a> {
    /// Name of a register number, without the table's prefix.
    pub register: &'a dyn Fn(u32) -> Option<String>,
    /// Text of a branch target, given its distance from the instruction.
    pub target: &'a dyn Fn(i64) -> String,
}

impl Syntax {
    /// Checks the table against its ISA. `docs/syntax.md` lists the rules.
    pub fn validate(&self, isa: &ISA) -> Result<(), String> {
        self.resolve(isa).map(drop)
    }

    /// Validates the table and works out every layout.
    pub fn resolve<'a>(&'a self, isa: &'a ISA) -> Result<ResolvedSyntax<'a>, String> {
        if self.comment.is_empty() {
            return Err("the comment marker is empty".into());
        }
        self.check_literal(&self.register_prefix)?;
        self.check_literal(&self.immediate_prefix)?;

        let mut names = HashSet::new();
        let mut forms = vec![];
        for form in &self.forms {
            let in_form = |e| format!("{}: {e}", form.name);
            if !names.insert(&form.name) {
                return Err(in_form("two forms have this name".into()));
            }
            forms.push(ResolvedForm::new(self, form, isa).map_err(in_form)?);
        }
        let aliases = self
            .aliases
            .iter()
            .map(|alias| {
                ResolvedAlias::new(self, alias, &forms)
                    .map_err(|e| format!("alias `{}`: {e}", alias.text))
            })
            .collect::<Result<_, _>>()?;
        let resolved = ResolvedSyntax {
            syntax: self,
            forms,
            aliases,
            decoder: isa.decode_index(),
        };
        resolved.check_coverage(isa)?;
        resolved.check_ambiguity()?;
        Ok(resolved)
    }

    fn check_literal(&self, text: &str) -> Result<(), String> {
        if text.contains(&self.comment) {
            return Err(format!("`{text}` contains the comment marker"));
        }
        if text.contains(char::is_control) {
            return Err(format!("{text:?} contains a control character"));
        }
        Ok(())
    }

    /// Splits `text` at its operands. `operands` lists what it must mention,
    /// each exactly once. A token's index is a position in that list.
    fn tokens(&self, text: &str, operands: &[(&str, &OperandKind)]) -> Result<Vec<Token>, String> {
        let mut tokens = vec![];
        let mut literal = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            literal += &rest[..at];
            rest = &rest[at + 1..];
            if let Some(tail) = rest.strip_prefix('$') {
                literal.push('$');
                rest = tail;
                continue;
            }
            let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let name;
            (name, rest) = match rest.strip_prefix('{') {
                Some(tail) => tail.split_once('}').ok_or("`${` is not closed")?,
                None => rest.split_at(rest.find(|c| !word(c)).unwrap_or(rest.len())),
            };
            let index = operands
                .iter()
                .position(|(operand, _)| *operand == name)
                .ok_or_else(|| format!("the text uses `{name}`, which is not an operand"))?;
            if tokens.contains(&Token::Operand(index)) {
                return Err(format!("the text uses `{name}` twice"));
            }
            if !literal.is_empty() {
                tokens.push(Token::Literal(std::mem::take(&mut literal)));
            }
            tokens.push(Token::Operand(index));
        }
        literal += rest;
        if !literal.is_empty() {
            tokens.push(Token::Literal(literal));
        }

        for (index, (name, _)) in operands.iter().enumerate() {
            if !tokens.contains(&Token::Operand(index)) {
                return Err(format!("the text does not use operand `{name}`"));
            }
        }
        if !matches!(&tokens[..], [Token::Literal(mnemonic), ..] if !mnemonic.starts_with(' ')) {
            return Err("the text must start with a mnemonic".into());
        }
        // The last operand that could run into the next one.
        let mut open = None;
        for token in &tokens {
            match token {
                Token::Literal(literal) => {
                    self.check_literal(literal)?;
                    open = None;
                }
                Token::Operand(index) => match operands[*index] {
                    (_, OperandKind::Names(names)) => {
                        // Only an empty name leaves the two next to each other.
                        open = open.filter(|_| names.iter().any(|(_, text)| text.is_empty()));
                    }
                    (name, _) => {
                        if let Some(before) = open.replace(name) {
                            return Err(format!("nothing separates `{before}` from `{name}`"));
                        }
                    }
                },
            }
        }
        Ok(tokens)
    }
}

impl<'a> ResolvedSyntax<'a> {
    /// Builds an instruction by the name of its form. Fails if it cannot be
    /// encoded.
    pub fn instruction(&self, form: &str, operands: &[i64]) -> Result<AsmInstruction, String> {
        let index = self
            .forms
            .iter()
            .position(|f| f.form.name == form)
            .ok_or_else(|| format!("no form is named {form}"))?;
        self.forms[index].encode(operands)?;
        Ok(AsmInstruction {
            form: index,
            operands: operands.to_vec(),
        })
    }

    /// The instruction's bits, in the low bits of the result.
    pub fn encode(&self, instruction: &AsmInstruction) -> Result<u64, String> {
        self.forms[instruction.form].encode(&instruction.operands)
    }

    /// Decodes an instruction of `width` bits. [`ISA::decode`] chooses the
    /// ISA's form.
    pub fn decode(&self, bits: u64, width: usize) -> Result<AsmInstruction, String> {
        let word = word_to_bits(bits.into(), width);
        let found = self
            .decoder
            .find(&word)
            // Bits above the width would be lost.
            .filter(|_| u128::from(bits) >> width == 0)
            .ok_or_else(|| format!("{bits:#x} is not an instruction"))?;
        let form = self
            .forms
            .iter()
            .position(|f| std::ptr::eq(f.encoding, found.form) && f.is_encoding(bits))
            .ok_or_else(|| {
                let (instruction, form) = (&found.instruction.name, &found.form.name);
                format!("{bits:#x} ({instruction}/{form}) has no assembly syntax")
            })?;
        let operands = self.forms[form].decode(bits)?;
        Ok(AsmInstruction { form, operands })
    }

    /// Every alias that means exactly this instruction, preferred or not.
    pub fn aliases_of(
        &self,
        instruction: &AsmInstruction,
    ) -> impl Iterator<Item = &ResolvedAlias<'a>> {
        self.aliases
            .iter()
            .filter(|alias| alias.applies(instruction))
    }

    /// Prints with the first preferred alias that applies, if any.
    pub fn format(
        &self,
        instruction: &AsmInstruction,
        names: &OperandNames,
    ) -> Result<String, String> {
        let alias = self.aliases_of(instruction).find(|a| a.alias.preferred);
        let text = alias.map_or(&self.forms[instruction.form].text, |a| &a.text);
        self.format_as(text, instruction, names)
    }

    /// Prints with the text of the form or of an alias that applies.
    pub fn format_as(
        &self,
        text: &[Token],
        instruction: &AsmInstruction,
        names: &OperandNames,
    ) -> Result<String, String> {
        // Rejects values that the instruction cannot hold.
        self.encode(instruction)?;
        let operands = &self.forms[instruction.form].operands;
        text.iter()
            .map(|token| match token {
                Token::Literal(literal) => Ok(literal.clone()),
                Token::Operand(index) => {
                    let value = instruction.operands[*index];
                    self.format_operand(&operands[*index], value, names)
                }
            })
            .collect()
    }

    fn format_operand(
        &self,
        operand: &ResolvedOperand,
        value: i64,
        names: &OperandNames,
    ) -> Result<String, String> {
        let name = &operand.operand.name;
        let register = |number: u32| {
            (names.register)(number)
                .map(|name| format!("{}{name}", self.syntax.register_prefix))
                .ok_or_else(|| format!("{name}: register {number} has no name"))
        };
        let prefix = &self.syntax.immediate_prefix;
        match &operand.operand.kind {
            OperandKind::Register => register(value as u32),
            OperandKind::RegisterList => {
                let listed = (0..32).filter(|n| value >> n & 1 == 1).map(register);
                Ok(listed.collect::<Result<Vec<_>, _>>()?.join(LIST_SEPARATOR))
            }
            OperandKind::Names(texts) => texts
                .iter()
                .find(|(encoded, _)| i64::from(*encoded) == value)
                .map(|(_, text)| text.clone())
                .ok_or_else(|| format!("{name}: {value} has no name")),
            OperandKind::PcRelative { .. } => Ok((names.target)(value)),
            OperandKind::SignMagnitude if value == NEGATIVE_ZERO => Ok(format!("{prefix}-0")),
            OperandKind::Immediate { .. }
            | OperandKind::OnesElsewhere
            | OperandKind::SignMagnitude
            | OperandKind::Rotated { .. } => Ok(format!("{prefix}{value}")),
            OperandKind::ExplicitRotation { step } => {
                let (rotation, unrotated) = operand.split(value as u64);
                let rotation = rotation * u64::from(*step);
                Ok(format!(
                    "{prefix}{unrotated}{LIST_SEPARATOR}{prefix}{rotation}"
                ))
            }
        }
    }

    /// Requires that the forms of each instruction are disjoint, and that they
    /// and the declared gaps cover every encoding the ISA allows.
    fn check_coverage(&self, isa: &ISA) -> Result<(), String> {
        let mut gaps = vec![];
        for gap in &self.syntax.gaps {
            let in_gap = |e| format!("gap in {}/{}: {e}", gap.instruction, gap.form);
            if gap.reason.trim().is_empty() {
                return Err(in_gap("no reason is given".into()));
            }
            let (_, encoding) = find_form(isa, &gap.instruction, &gap.form).map_err(in_gap)?;
            let fields = fields(encoding).map_err(in_gap)?;
            let pattern = fix_fields(encoding, &fields, &gap.fixed).map_err(in_gap)?;
            let patterns = leave_out(encoding, &fields, vec![pattern], &gap.except);
            gaps.push((encoding, patterns.map_err(in_gap)?));
        }
        for instruction in &isa.instructions {
            let forms: Vec<_> = self
                .forms
                .iter()
                .filter(|f| std::ptr::eq(f.instruction, instruction))
                .collect();
            for (i, a) in forms.iter().enumerate() {
                for b in &forms[i + 1..] {
                    if let Some(both) = a.shared_encoding(b) {
                        let (a, b, both) = (&a.form.name, &b.form.name, show(&both.bits));
                        let name = &instruction.name;
                        return Err(format!("{name}: {a} and {b} both encode {both}"));
                    }
                }
            }
            for encoding in &instruction.forms {
                let at = |e| format!("{}/{}: {e}", instruction.name, encoding.name);
                let forms: Vec<_> = forms
                    .iter()
                    .filter(|f| std::ptr::eq(f.encoding, encoding))
                    .collect();
                let mut rest = patterns(encoding.incomplete_patterns());
                for form in &forms {
                    rest = subtract(rest, &form.selection);
                }
                for (_, gap) in gaps.iter().filter(|(of, _)| std::ptr::eq(*of, encoding)) {
                    // A gap must be real, or it would hide a later mistake.
                    if let Some(form) = forms.iter().find(|f| f.shares(gap)) {
                        let form = &form.form.name;
                        return Err(at(format!("a declared gap overlaps {form}")));
                    }
                    if common_encoding(encoding, &rest, gap).is_none() {
                        return Err(at("a declared gap matches nothing".into()));
                    }
                    rest = subtract(rest, gap);
                }
                let rest = rest.into_iter().map(|pattern| pattern.bits).collect();
                let rest = encoding.keep_fields_different(rest);
                if let Some(missing) = rest.iter().map(|bits| show(bits)).min() {
                    return Err(at(format!("no assembly syntax for {missing}")));
                }
            }
        }
        Ok(())
    }

    /// Requires that no text can mean two instructions, as far as the table
    /// can tell. It does not know register names, so it compares an operand
    /// only with operands, and a name such as `r1` with other names.
    fn check_ambiguity(&self) -> Result<(), String> {
        let forms = self
            .forms
            .iter()
            .map(|form| (form, &form.text, form.alternatives(&form.text, None)));
        let aliases = self.aliases.iter().map(|a| {
            let form = &self.forms[a.target];
            (form, &a.text, form.alternatives(&a.text, Some(a.alias)))
        });
        let texts: Vec<_> = forms.chain(aliases).collect();
        for (i, (form, text, alternatives)) in texts.iter().enumerate() {
            for (j, (other, other_text, other_alternatives)) in texts.iter().enumerate().skip(i) {
                let sides = [alternatives, other_alternatives].map(|pieces| Spelling {
                    literal: "",
                    pieces,
                    choices: vec![],
                });
                let Some(choices) = same_text(sides, i == j) else {
                    continue;
                };
                if form.shares_values(text, other, other_text) {
                    let example: String = alternatives
                        .iter()
                        .zip(&choices)
                        .map(|(texts, &choice)| texts[choice].as_str())
                        .collect();
                    let (a, b) = (&form.form.name, &other.form.name);
                    return Err(format!("`{example}` is ambiguous between {a} and {b}"));
                }
            }
        }
        Ok(())
    }
}

const LIST_SEPARATOR: &str = ", ";
/// Shortest list that [`AliasOperand::Several`] accepts.
const SEVERAL: usize = 2;
/// Stands for any register in the texts that [`same_text`] compares.
const REGISTER: &str = "<register>";

/// One of two texts that [`same_text`] compares.
#[derive(Clone)]
struct Spelling<'t> {
    /// What is left of the current piece.
    literal: &'t str,
    /// Later pieces, each with alternative spellings.
    pieces: &'t [Vec<String>],
    /// The alternative taken for each earlier piece.
    choices: Vec<usize>,
}

/// Finds a text that both sides can spell, as the first side's choices. With
/// `differ`, the sides must choose differently, to compare a text with itself.
fn same_text(mut sides: [Spelling; 2], differ: bool) -> Option<Vec<usize>> {
    // One literal starts with the other, so the shorter one is shared.
    let shared = sides[0].literal.len().min(sides[1].literal.len());
    for side in &mut sides {
        side.literal = &side.literal[shared..];
    }
    let next = |side: &Spelling| side.literal.is_empty() && !side.pieces.is_empty();
    if let Some(i) = sides.iter().position(next) {
        let (alternatives, pieces) = sides[i].pieces.split_first()?;
        let other = sides[1 - i].literal;
        let fits = |text: &str| text.starts_with(other) || other.starts_with(text);
        let choices = alternatives.iter().enumerate();
        return choices.filter(|(_, t)| fits(t)).find_map(|(choice, text)| {
            let mut sides = sides.clone();
            sides[i].literal = text;
            sides[i].pieces = pieces;
            sides[i].choices.push(choice);
            same_text(sides, differ)
        });
    }
    let [a, b] = sides;
    let ended = a.literal.is_empty() && b.literal.is_empty();
    (ended && !(differ && a.choices == b.choices)).then_some(a.choices)
}

impl<'a> ResolvedForm<'a> {
    fn new(syntax: &Syntax, form: &'a AsmForm, isa: &'a ISA) -> Result<Self, String> {
        let valid = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
        if !form.name.starts_with(|c: char| c.is_ascii_uppercase()) || !form.name.chars().all(valid)
        {
            return Err("a name needs upper-case letters, digits and `_`".into());
        }
        if matches!(&form.side_effects, Some(effect) if effect.trim().is_empty()) {
            return Err("the effect that the ISA does not describe has no text".into());
        }
        let (instruction, encoding) = find_form(isa, &form.instruction, &form.form)?;
        let fields = fields(encoding)?;
        if let Some((name, _)) = form.fixed.iter().find(|(_, v)| !is_concrete(v)) {
            return Err(format!("field `{name}` is fixed to more than one value"));
        }
        let pattern = fix_fields(encoding, &fields, &form.fixed)?;
        let operands = form
            .operands
            .iter()
            .map(|operand| {
                ResolvedOperand::new(syntax, operand, &fields, pattern.len())
                    .map_err(|e| format!("operand `{}`: {e}", operand.name))
            })
            .collect::<Result<Vec<_>, _>>()?;

        for (name, (_, range)) in &fields {
            let fixed = form.fixed.iter().any(|(n, _)| n == name);
            let used = form.operands.iter().flat_map(|o| &o.fields);
            match usize::from(fixed) + used.filter(|n| n == name).count() {
                0 if !pattern.bits[range.clone()].iter().all(Bit::is_concrete) => {
                    return Err(format!("field `{name}` is neither fixed nor in an operand"));
                }
                0 | 1 => {}
                _ => return Err(format!("field `{name}` is used twice")),
            }
        }
        let named: Vec<_> = form
            .operands
            .iter()
            .map(|o| (o.name.as_str(), &o.kind))
            .collect();
        let mut names = HashSet::new();
        if let Some((name, _)) = named.iter().find(|(name, _)| !names.insert(name)) {
            return Err(format!("two operands are named `{name}`"));
        }

        let allowed = patterns(encoding.incomplete_patterns());
        if allowed.is_empty() {
            return Err("the ISA allows none of its encodings".into());
        }
        let mut selection = vec![pattern.clone()];
        for operand in &operands {
            selection = operand.restrict(&allowed, selection)?;
        }
        let selection = leave_out(encoding, &fields, selection, &form.except)?;
        let mut incomplete = intersect(&allowed, &selection);
        let distinct = distinct_operands(
            instruction,
            encoding,
            &fields,
            &pattern,
            &operands,
            &mut incomplete,
        )?;
        // The order must not depend on the set above.
        incomplete.sort_by_cached_key(|encoding| show(&encoding.bits));
        let form = Self {
            form,
            instruction,
            encoding,
            text: syntax.tokens(&form.text, &named)?,
            operands,
            pattern,
            incomplete,
            distinct,
            selection,
        };
        if !form.shares(&[BitPattern::variable(form.pattern.len())]) {
            return Err("the ISA allows none of its encodings".into());
        }
        Ok(form)
    }

    /// Whether one of these patterns matches an encoding of this form.
    fn shares(&self, patterns: &[BitPattern]) -> bool {
        common_encoding(self.encoding, &self.incomplete, patterns).is_some()
    }

    /// The bits of an instruction with these operand values, in the low bits
    /// of the result.
    pub fn encode(&self, values: &[i64]) -> Result<u64, String> {
        let at = |e| format!("{}: {e}", self.form.name);
        if values.len() != self.operands.len() {
            let (want, got) = (self.operands.len(), values.len());
            return Err(at(format!("{want} operands expected, {got} given")));
        }
        let mut bits = self
            .pattern
            .bits
            .iter()
            .fold(0, |bits: u64, bit| bits << 1 | u64::from(*bit == Bit::High));
        for (operand, &value) in self.operands.iter().zip(values) {
            // Replace constant bits too, so that a conflict is found below.
            bits &= !operand.insert(u64::MAX);
            bits |= operand.insert(operand.encode(value).map_err(at)?);
        }
        if let Some(pair) = self.equal_operands(bits) {
            let [a, b] = pair.map(|index| &self.operands[index].operand.name);
            return Err(at(format!("{a} and {b} must be different registers")));
        }
        if !self.is_encoding(bits) {
            // One register is often the reason, whatever the other operands are.
            let forbidden = self.operands.iter().zip(values).find(|(operand, _)| {
                let raw = operand.raw_bits(operand.extract(bits));
                operand.operand.kind == OperandKind::Register
                    && !self.shares(&[operand.fix(self.pattern.clone(), &raw)])
            });
            return Err(at(match forbidden {
                Some((operand, value)) => {
                    format!("{} cannot be register {value}", operand.operand.name)
                }
                None => format!("the ISA does not allow {bits:#x}"),
            }));
        }
        Ok(bits)
    }

    /// Operand values of an instruction of this form.
    pub fn decode(&self, bits: u64) -> Result<Vec<i64>, String> {
        let at = |e| format!("{}: {e}", self.form.name);
        if !self.is_encoding(bits) {
            return Err(at(format!("{bits:#x} is not an encoding of this form")));
        }
        self.operands
            .iter()
            .map(|operand| operand.decode(operand.extract(bits)).map_err(at))
            .collect()
    }

    /// The first pair of `distinct` operands that are equal in these bits.
    fn equal_operands(&self, bits: u64) -> Option<[usize; 2]> {
        let raw = |index: usize| self.operands[index].extract(bits);
        let mut pairs = self.distinct.iter().copied();
        pairs.find(|&[a, b]| raw(a) == raw(b))
    }

    /// Whether this word is an instruction of this form. This checks both the
    /// patterns and the operands that must differ.
    pub fn is_encoding(&self, bits: u64) -> bool {
        let width = self.pattern.len();
        let word = BitPattern::new(word_to_bits(bits.into(), width));
        u128::from(bits) >> width == 0
            && self.incomplete.iter().any(|p| p.covers(&word))
            && self.equal_operands(bits).is_none()
    }

    /// Patterns that match every encoding of this form, sorted. They may overlap
    /// each other. What is missing is `distinct`: they also match words in which
    /// two such operands are equal, which are not instructions. Listing only the
    /// others needs far more patterns. Use [`Self::is_encoding`] for a word, and
    /// check `distinct` too wherever that is not possible.
    pub fn incomplete_patterns(&self) -> &[BitPattern] {
        &self.incomplete
    }

    /// An encoding that both forms have.
    fn shared_encoding(&self, other: &Self) -> Option<BitPattern> {
        common(&self.selection, &other.selection)?;
        let ours = overlaps(&self.incomplete, &other.incomplete);
        let mut ours = ours.flat_map(|p| self.encoding.keep_fields_different(vec![p.bits]));
        ours.find_map(|bits| {
            let both = other.encoding.keep_fields_different(vec![bits]);
            both.into_iter().next().map(BitPattern::new)
        })
    }

    /// Spellings of each token of the form's text or of `alias`. A placeholder
    /// stands for any register or number, and a register list has one spelling
    /// for each length.
    fn alternatives(&self, text: &[Token], alias: Option<&Alias>) -> Vec<Vec<String>> {
        let shortest = |index: usize| match alias.map(|alias| &alias.operands[index]) {
            Some(AliasOperand::Several(_)) => SEVERAL,
            _ => 0,
        };
        text.iter()
            .map(|token| match token {
                Token::Literal(literal) => vec![literal.clone()],
                Token::Operand(index) => match &self.operands[*index].operand.kind {
                    OperandKind::Names(names) => names.iter().map(|(_, n)| n.clone()).collect(),
                    OperandKind::Register => vec![REGISTER.into()],
                    OperandKind::RegisterList => (shortest(*index)
                        ..=self.operands[*index].bits.len())
                        .map(|length| vec![REGISTER; length].join(LIST_SEPARATOR))
                        .collect(),
                    OperandKind::Immediate { .. }
                    | OperandKind::OnesElsewhere
                    | OperandKind::PcRelative { .. }
                    | OperandKind::SignMagnitude
                    | OperandKind::Rotated { .. } => vec!["<number>".into()],
                    OperandKind::ExplicitRotation { .. } => {
                        vec![["<number>"; 2].join(LIST_SEPARATOR)]
                    }
                },
            })
            .collect()
    }

    /// Whether two forms with the same shape of text can have equal operands.
    /// Operands with different layouts are assumed to share a value unless both
    /// have [`ResolvedOperand::value_bits`].
    fn shares_values(&self, text: &[Token], other: &Self, other_text: &[Token]) -> bool {
        let (ours, theirs) = (self.unnamed(text), other.unnamed(other_text));
        let is_list = |o: &&ResolvedOperand| o.operand.kind == OperandKind::RegisterList;
        // A list can stand opposite several operands, so none can be paired.
        if !ours.iter().map(is_list).eq(theirs.iter().map(is_list)) {
            return true;
        }
        let raw = |form: &Self, operand: &ResolvedOperand| -> Vec<_> {
            let last = form.pattern.len() - 1;
            let value = |e: &BitPattern| operand.bits.iter().map(|b| e.bits[last - b]).collect();
            let patterns: HashSet<_> = form.incomplete.iter().map(value).collect();
            patterns.into_iter().map(BitPattern::new).collect()
        };
        ours.iter().zip(&theirs).all(|(a, b)| {
            if a.same_layout(b) {
                return common(&raw(self, a), &raw(other, b)).is_some();
            }
            let (Some(a_bits), Some(b_bits)) = (a.value_bits(), b.value_bits()) else {
                return true;
            };
            let theirs = raw(other, b);
            raw(self, a).iter().any(|a| {
                let ours = (&a_bits[..], a);
                theirs.iter().any(|b| can_be_equal(ours, (&b_bits, b)))
            })
        })
    }

    /// Operands whose names the table does not know, in the order of `text`.
    fn unnamed(&self, text: &[Token]) -> Vec<&ResolvedOperand<'a>> {
        text.iter()
            .filter_map(|token| match token {
                Token::Operand(index) => Some(&self.operands[*index]),
                Token::Literal(_) => None,
            })
            .filter(|operand| !matches!(operand.operand.kind, OperandKind::Names(_)))
            .collect()
    }
}

impl<'a> ResolvedOperand<'a> {
    fn new(
        syntax: &Syntax,
        operand: &'a Operand,
        fields: &Fields,
        instruction_width: usize,
    ) -> Result<Self, String> {
        let mut bits = vec![];
        let mut first_width = 0;
        for name in &operand.fields {
            let (field, range) = fields
                .get(name.as_str())
                .ok_or_else(|| format!("the ISA has no field `{name}`"))?;
            let is_register = field.is_register_read || field.is_register_write;
            if is_register != (operand.kind == OperandKind::Register) {
                let is = if is_register { "is" } else { "is not" };
                return Err(format!("field `{name}` {is} a register field in the ISA"));
            }
            if bits.is_empty() {
                first_width = range.len();
            }
            bits.extend(range.clone().map(|index| instruction_width - 1 - index));
        }
        bits.reverse();

        let check = |ok: bool, problem: &str| ok.then_some(()).ok_or(problem.to_owned());
        let width = bits.len();
        let zeros = usize::from(operand.low_zeros);
        check(width > 0, "no fields")?;
        check(width + zeros <= 32, "wider than 32 bits")?;
        match &operand.kind {
            OperandKind::Immediate { .. }
            | OperandKind::OnesElsewhere
            | OperandKind::PcRelative { .. } => {}
            OperandKind::SignMagnitude => check(
                first_width == 1 && width > 1,
                "needs a sign field of one bit, then a magnitude",
            )?,
            OperandKind::Register
            | OperandKind::RegisterList
            | OperandKind::Rotated { .. }
            | OperandKind::ExplicitRotation { .. }
            | OperandKind::Names(_) => check(zeros == 0, "this kind has no low zeros")?,
        }
        if let OperandKind::Rotated { step, .. } | OperandKind::ExplicitRotation { step } =
            operand.kind
        {
            check(first_width < width, "needs a rotation field, then a value")?;
            let largest = ((1u64 << first_width) - 1) * u64::from(step);
            check(
                (1..32).contains(&largest),
                "rotations must be from 0 to at most 31 bits",
            )?;
        }
        if let OperandKind::Names(names) = &operand.kind {
            check(!names.is_empty(), "no names")?;
            let (mut values, mut texts) = (HashSet::new(), HashSet::new());
            for (value, text) in names {
                syntax.check_literal(text)?;
                check(u64::from(*value) >> width == 0, "a value is too wide")?;
                check(values.insert(value), "a value has two names")?;
                check(texts.insert(text), "two values have the same name")?;
            }
        }
        Ok(Self {
            operand,
            bits,
            first_width,
        })
    }

    /// Fields' bits that stand for `value`.
    pub fn encode(&self, value: i64) -> Result<u64, String> {
        let raw = self.propose(value);
        if self.interpret(raw) == Some(value) {
            return Ok(raw);
        }
        let step = 1i64 << self.operand.low_zeros;
        let aligned = value.wrapping_sub(self.base()) % step == 0;
        let problem = match &self.operand.kind {
            OperandKind::OnesElsewhere => "does not have ones outside its fields".into(),
            _ if !aligned && self.base() != 0 => {
                format!("is not {} plus a multiple of {step}", self.base())
            }
            _ if !aligned => format!("is not a multiple of {step}"),
            OperandKind::Names(_) => "has no name".into(),
            OperandKind::Rotated { .. } => "is not a rotated immediate".into(),
            OperandKind::ExplicitRotation { .. } => "has no larger rotation than it needs".into(),
            _ => "is out of range".into(),
        };
        Err(format!("{} {value} {problem}", self.operand.name))
    }

    /// The value that fields' bits stand for.
    pub fn decode(&self, raw: u64) -> Result<i64, String> {
        self.interpret(raw)
            .ok_or_else(|| format!("{} has no text for {raw:#x}", self.operand.name))
    }

    /// Puts fields' bits at their places in an instruction.
    pub fn insert(&self, raw: u64) -> u64 {
        let place = |(i, bit): (usize, &usize)| (raw >> i & 1) << bit;
        self.bits.iter().enumerate().map(place).sum()
    }

    /// Takes the fields' bits out of an instruction.
    pub fn extract(&self, instruction: u64) -> u64 {
        let place = |(i, bit): (usize, &usize)| (instruction >> bit & 1) << i;
        self.bits.iter().enumerate().map(place).sum()
    }

    /// Distance that fields of zero stand for.
    fn base(&self) -> i64 {
        match self.operand.kind {
            OperandKind::PcRelative { offset } => offset.into(),
            _ => 0,
        }
    }

    /// Every bit of the value, least significant first, if each is a constant or
    /// a copy of a field's bit.
    fn value_bits(&self) -> Option<Vec<ValueBit>> {
        let (signed, outside) = match self.operand.kind {
            OperandKind::Immediate { signed } => (signed, false),
            OperandKind::OnesElsewhere => (false, true),
            _ => return None,
        };
        let width = self.bits.len();
        let zeros = usize::from(self.operand.low_zeros);
        let bit = |at: usize| match at.checked_sub(zeros) {
            Some(raw) if raw < width => ValueBit::Field(raw),
            Some(_) if signed => ValueBit::Field(width - 1),
            _ => ValueBit::Constant(outside && at < 32),
        };
        Some((0..64).map(bit).collect())
    }

    /// Width of the fields after the first.
    fn rest_width(&self) -> usize {
        self.bits.len() - self.first_width
    }

    /// Values of the first field and of the rest.
    fn split(&self, raw: u64) -> (u64, u64) {
        let width = self.rest_width();
        (raw >> width, raw & ((1 << width) - 1))
    }

    /// The fields' bits with the smallest rotation that gives `value`.
    fn smallest_rotation(&self, step: u8, value: u32) -> Option<u64> {
        let width = self.rest_width();
        (0..1u64 << self.first_width)
            .map(|n| (n, value.rotate_left(n as u32 * u32::from(step)).into()))
            .find(|(_, unrotated): &(u64, u64)| unrotated >> width == 0)
            .map(|(n, unrotated)| n << width | unrotated)
    }

    /// Patterns, in the operand's fields, whose value a smaller rotation also
    /// gives. Undoing part of a rotation must leave no bits outside the field.
    fn redundant_rotations(&self, step: u8) -> Vec<BitPattern> {
        let width = self.rest_width();
        let mut patterns: Vec<BitPattern> = vec![];
        for rotation in 1..1u32 << self.first_width {
            for undone in 1..=rotation {
                let moved = |bit: usize| (1u32 << bit).rotate_right(undone * u32::from(step));
                let mut bits = word_to_bits(rotation.into(), self.first_width);
                bits.extend((0..width).rev().map(|bit| match moved(bit) >> width {
                    0 => Bit::Var,
                    _ => Bit::Low,
                }));
                let pattern = BitPattern::new(bits);
                if !patterns.iter().any(|p| p.covers(&pattern)) {
                    patterns.push(pattern);
                }
            }
        }
        patterns
    }

    /// Value of any fields' bits, or `None` if this operand cannot have them.
    fn interpret(&self, raw: u64) -> Option<i64> {
        let zeros = self.operand.low_zeros;
        let signed = || {
            let unused = 64 - self.bits.len();
            ((raw << unused) as i64) >> unused
        };
        Some(match &self.operand.kind {
            OperandKind::Register
            | OperandKind::RegisterList
            | OperandKind::Immediate { signed: false } => (raw as i64) << zeros,
            OperandKind::Immediate { signed: true } | OperandKind::PcRelative { .. } => {
                (signed() << zeros) + self.base()
            }
            OperandKind::OnesElsewhere => {
                let fields = ((1u64 << self.bits.len()) - 1) << zeros;
                (u64::from(u32::MAX) & !fields | raw << zeros) as i64
            }
            OperandKind::SignMagnitude => match self.split(raw) {
                (0, 0) => NEGATIVE_ZERO,
                (0, magnitude) => -((magnitude as i64) << zeros),
                (_, magnitude) => (magnitude as i64) << zeros,
            },
            OperandKind::Rotated { step, .. } | OperandKind::ExplicitRotation { step } => {
                let (rotation, unrotated) = self.split(raw);
                let value = (unrotated as u32).rotate_right(rotation as u32 * u32::from(*step));
                let smallest = self.smallest_rotation(*step, value) == Some(raw);
                match self.operand.kind {
                    OperandKind::Rotated { signed: false, .. } if smallest => value.into(),
                    OperandKind::Rotated { signed: true, .. } if smallest => (value as i32).into(),
                    OperandKind::ExplicitRotation { .. } if !smallest => raw as i64,
                    _ => return None,
                }
            }
            OperandKind::Names(names) => {
                names.iter().find(|(v, _)| u64::from(*v) == raw)?;
                raw as i64
            }
        })
    }

    /// The only fields' bits that could stand for `value`. The caller checks
    /// them with [`Self::interpret`], which finds range and alignment errors.
    fn propose(&self, value: i64) -> u64 {
        let zeros = self.operand.low_zeros;
        let mask = (1 << self.bits.len()) - 1;
        match &self.operand.kind {
            OperandKind::SignMagnitude if value == NEGATIVE_ZERO => 0,
            OperandKind::SignMagnitude => {
                let (_, magnitude) = self.split(value.unsigned_abs() >> zeros);
                u64::from(value >= 0) << self.rest_width() | magnitude
            }
            OperandKind::Rotated { step, .. } => {
                self.smallest_rotation(*step, value as u32).unwrap_or(0)
            }
            _ => (value.wrapping_sub(self.base()) >> zeros) as u64 & mask,
        }
    }

    /// Whether equal raw values always mean the same value.
    fn same_layout(&self, other: &Self) -> bool {
        let layout = |o: &Self| (o.bits.len(), o.operand.low_zeros);
        let splits = matches!(
            self.operand.kind,
            OperandKind::Rotated { .. } | OperandKind::ExplicitRotation { .. }
        );
        self.operand.kind == other.operand.kind
            && layout(self) == layout(other)
            && (!splits || self.first_width == other.first_width)
    }

    /// Limits `encodings` to the values that this operand can have.
    fn restrict(
        &self,
        allowed: &[BitPattern],
        encodings: Vec<BitPattern>,
    ) -> Result<Vec<BitPattern>, String> {
        let any = BitPattern::variable(allowed[0].len());
        let redundant = |step| -> Vec<_> {
            let place = |bits: BitPattern| self.fix(any.clone(), &bits.bits);
            let patterns = self.redundant_rotations(step);
            patterns.into_iter().map(place).collect()
        };
        let names = match &self.operand.kind {
            OperandKind::Names(names) => names,
            OperandKind::Rotated { step, .. } => {
                return Ok(subtract(encodings, &redundant(*step)));
            }
            OperandKind::ExplicitRotation { step } => {
                return Ok(intersect(&encodings, &redundant(*step)));
            }
            _ => return Ok(encodings),
        };
        let mut unnamed = vec![any.clone()];
        for (value, text) in names {
            let pattern = self.fix(any.clone(), &self.raw_bits((*value).into()));
            if common(allowed, from_ref(&pattern)).is_none() {
                let name = &self.operand.name;
                return Err(format!(
                    "operand `{name}`: the ISA does not allow `{text}` ({value})"
                ));
            }
            unnamed = subtract(unnamed, &[pattern]);
        }
        // The ISA often excludes the same values. Leaving those out here keeps
        // the patterns few and large.
        unnamed.retain(|pattern| common(allowed, from_ref(pattern)).is_some());
        Ok(subtract(encodings, &unnamed))
    }

    /// Sets the operand's bits, most significant first, in a pattern for the
    /// whole instruction.
    fn fix(&self, mut pattern: BitPattern, bits: &[Bit]) -> BitPattern {
        let last = pattern.len() - 1;
        for (at, bit) in self.bits.iter().rev().zip(bits) {
            pattern.bits[last - at] = *bit;
        }
        pattern
    }

    fn raw_bits(&self, raw: u64) -> Vec<Bit> {
        word_to_bits(raw.into(), self.bits.len())
    }
}

impl<'a> ResolvedAlias<'a> {
    fn new(syntax: &Syntax, alias: &'a Alias, forms: &[ResolvedForm]) -> Result<Self, String> {
        let target = forms
            .iter()
            .position(|f| f.form.name == alias.target)
            .ok_or_else(|| format!("no form is named {}", alias.target))?;
        let form = &forms[target];
        if alias.operands.len() != form.operands.len() {
            let (want, got) = (form.operands.len(), alias.operands.len());
            return Err(format!("{} has {want} operands, {got} given", alias.target));
        }
        // Each name, with the first target operand that uses it.
        let mut named: Vec<(&str, usize)> = vec![];
        let mut pattern = form.pattern.clone();
        for (index, operand) in form.operands.iter().enumerate() {
            match &alias.operands[index] {
                AliasOperand::Value(value) => {
                    pattern = operand.fix(pattern, &operand.raw_bits(operand.encode(*value)?));
                }
                AliasOperand::Several(name)
                    if operand.operand.kind != OperandKind::RegisterList =>
                {
                    return Err(format!("`{name}` is not a register list"));
                }
                AliasOperand::Named(name) | AliasOperand::Several(name) => {
                    match named.iter().find(|(n, _)| n == name) {
                        None => named.push((name, index)),
                        Some((_, first)) if form.operands[*first].same_layout(operand) => {}
                        Some(_) => return Err(format!("`{name}` is used for different operands")),
                    }
                }
            }
        }
        let same = |a: usize, b: usize| match (&alias.operands[a], &alias.operands[b]) {
            (AliasOperand::Named(a), AliasOperand::Named(b)) => a == b,
            _ => false,
        };
        if !form.shares(&[pattern]) || form.distinct.iter().any(|[a, b]| same(*a, *b)) {
            return Err("the ISA allows none of its encodings".into());
        }
        let operands: Vec<_> = named
            .iter()
            .map(|&(name, index)| (name, &form.operands[index].operand.kind))
            .collect();
        let mut text = syntax.tokens(&alias.text, &operands)?;
        for token in &mut text {
            if let Token::Operand(index) = token {
                *index = named[*index].1;
            }
        }
        Ok(Self {
            alias,
            target,
            text,
        })
    }

    /// Whether the alias can spell this instruction.
    pub fn applies(&self, instruction: &AsmInstruction) -> bool {
        let mut named = HashMap::new();
        self.target == instruction.form
            && self
                .alias
                .operands
                .iter()
                .zip(&instruction.operands)
                .all(|(operand, value)| match operand {
                    AliasOperand::Value(fixed) => fixed == value,
                    AliasOperand::Several(_) if (value.count_ones() as usize) < SEVERAL => false,
                    AliasOperand::Named(name) | AliasOperand::Several(name) => {
                        named.insert(name, value).unwrap_or(value) == value
                    }
                })
    }
}

fn find_form<'a>(
    isa: &'a ISA,
    instruction: &str,
    form: &str,
) -> Result<(&'a Instruction, &'a InstructionForm), String> {
    let mut found = isa
        .instructions
        .iter()
        .filter(|i| i.name == instruction)
        .flat_map(|i| i.forms.iter().map(move |f| (i, f)))
        .filter(|(_, f)| f.name == form);
    match (found.next(), found.next()) {
        (Some(found), None) => Ok(found),
        (None, _) => Err(format!("the ISA has no form {instruction}/{form}")),
        _ => Err(format!("the ISA has two forms {instruction}/{form}")),
    }
}

/// Named fields, with their bit indexes from the most significant bit.
type Fields<'a> = BTreeMap<&'a str, (&'a InstructionField, Range<usize>)>;

fn fields(encoding: &InstructionForm) -> Result<Fields<'_>, String> {
    if encoding.width() > 64 {
        return Err("instructions wider than 64 bits are not supported".into());
    }
    let mut fields = BTreeMap::new();
    let mut start = 0;
    for field in &encoding.fields {
        let range = start..start + field.width();
        start = range.end;
        match &field.name {
            Some(name) if fields.insert(name.as_str(), (field, range)).is_some() => {
                return Err(format!("the ISA has two fields named `{name}`"));
            }
            None if !is_concrete(&field.pattern) => {
                return Err("the ISA has an unnamed field with free bits".into());
            }
            _ => {}
        }
    }
    Ok(fields)
}

/// The form's constant bits with some fields limited to a pattern.
fn fix_fields(
    encoding: &InstructionForm,
    fields: &Fields,
    fixed: &[(FieldName, BitPattern)],
) -> Result<BitPattern, String> {
    let constant = encoding.fields.iter().flat_map(|f| f.pattern.bits.clone());
    let mut pattern = BitPattern::new(constant.collect());
    let mut names = HashSet::new();
    for (name, value) in fixed {
        let (field, range) = fields
            .get(name.as_str())
            .ok_or_else(|| format!("the ISA has no field `{name}` to fix"))?;
        if !names.insert(name) {
            return Err(format!("field `{name}` is fixed twice"));
        }
        if !field.pattern.covers(value) {
            let (want, got) = (show(&field.pattern.bits), show(&value.bits));
            return Err(format!("field `{name}` is {want}, so it cannot be {got}"));
        }
        pattern.bits[range.clone()].copy_from_slice(&value.bits);
    }
    Ok(pattern)
}

/// What is left of `selection` without the encodings that have an excepted value.
fn leave_out(
    encoding: &InstructionForm,
    fields: &Fields,
    selection: Vec<BitPattern>,
    except: &[(FieldName, BitPattern)],
) -> Result<Vec<BitPattern>, String> {
    except.iter().try_fold(selection, |rest, exception| {
        let excluded = [fix_fields(encoding, fields, from_ref(exception))?];
        if common(&rest, &excluded).is_none() {
            let (name, value) = exception;
            let value = show(&value.bits);
            return Err(format!("no encoding has the excepted {value} in `{name}`"));
        }
        Ok(subtract(rest, &excluded))
    })
}

/// The pairs of operands that a condition of the form keeps different. If one
/// side is fixed instead of an operand, its value is removed from `encodings`.
fn distinct_operands(
    instruction: &Instruction,
    encoding: &InstructionForm,
    fields: &Fields,
    pattern: &BitPattern,
    operands: &[ResolvedOperand],
    encodings: &mut Vec<BitPattern>,
) -> Result<Vec<[usize; 2]>, String> {
    let mut distinct = vec![];
    for names in encoding.when.distinct_fields() {
        let [a, b] = names;
        let range = |name| match fields.get(name) {
            Some((_, range)) => Ok(range.clone()),
            None => Err(format!("the ISA has no field `{name}` to compare")),
        };
        let ranges = [range(a)?, range(b)?];
        let fixed = |i: usize| {
            let bits = &pattern.bits[ranges[i].clone()];
            bits.iter().all(Bit::is_concrete).then_some(bits)
        };
        if let Some((fixed, other)) = [(0, 1), (1, 0)]
            .into_iter()
            .find_map(|(i, other)| Some((fixed(i)?, other)))
        {
            let mut equal = BitPattern::variable(pattern.len());
            equal.bits[ranges[other].clone()].copy_from_slice(fixed);
            *encodings = subtract(std::mem::take(encodings), &[equal]);
            continue;
        }
        // Only a whole register is known to differ if its field does.
        let operand = |name| {
            operands
                .iter()
                .position(|o| o.operand.kind == OperandKind::Register && o.operand.fields == [name])
        };
        let [Some(a), Some(b)] = names.map(operand) else {
            return Err(format!(
                "fields `{a}` and `{b}` must differ, so each must be fixed or a register operand"
            ));
        };
        let [ours, theirs] = names.map(|name| selectors(instruction, encoding, name));
        if ours != theirs {
            let [a, b] = names;
            return Err(format!(
                "fields `{a}` and `{b}` must differ, but the effects do not use them for the \
                 same registers"
            ));
        }
        distinct.push([a.min(b), a.max(b)]);
    }
    distinct.sort_unstable();
    distinct.dedup();
    Ok(distinct)
}

/// Every way in which the effects calculate a register's number from a field,
/// with an empty name for the field, so that those of two fields can be compared.
fn selectors(instruction: &Instruction, encoding: &InstructionForm, field: &str) -> HashSet<Expr> {
    struct Search<'a> {
        encoding: &'a InstructionForm,
        field: &'a str,
        found: HashSet<Expr>,
    }
    impl Search<'_> {
        /// The expression without derived values, and with a nameless field.
        fn resolve(&self, expression: Expr) -> Expr {
            match expression {
                Expr::DerivedValue(name) => {
                    let mut derived = self.encoding.derived_values.iter();
                    match derived.find(|value| value.name == name) {
                        Some(value) => self.resolve(value.value.clone()),
                        None => Expr::DerivedValue(name),
                    }
                }
                Expr::Operand(OperandRef::RegisterField(RegisterRef::FromField(name)))
                    if name == self.field =>
                {
                    register_field("")
                }
                Expr::Operand(OperandRef::ImmediateField(name)) if name == self.field => {
                    immediate_field("")
                }
                other => other.map_children(|child| self.resolve(child)),
            }
        }

        /// Takes a register's number if it depends on the field.
        fn select(&mut self, number: &Expr) {
            if uses_nameless_field(number) {
                self.found.insert(number.clone());
            }
        }

        fn visit(&mut self, expression: &Expr) {
            if let Expr::ReadRegister { register, .. } = expression {
                self.select(register);
            }
            expression.visit_children(|child| self.visit(child));
        }
    }
    fn uses_nameless_field(expression: &Expr) -> bool {
        let mut uses = *expression == register_field("") || *expression == immediate_field("");
        expression.visit_children(|child| uses |= uses_nameless_field(child));
        uses
    }

    let mut search = Search {
        encoding,
        field,
        found: HashSet::new(),
    };
    for case in &encoding.undefined {
        let condition = search.resolve(case.condition.clone());
        search.visit(&condition);
    }
    for effect in &instruction.effects {
        let number = search.resolve(effect.destination().clone());
        if !effect.is_memory() {
            search.select(&number);
        }
        search.visit(&number);
        let (guard, value): (_, Vec<_>) = match effect {
            Effect::WriteRegister { guard, value, .. } => (guard, value.parts().collect()),
            Effect::WriteMemory { guard, value, .. } => (guard, vec![value]),
        };
        for part in [guard].into_iter().chain(value) {
            let part = search.resolve(part.clone());
            search.visit(&part);
        }
    }
    search.found
}

fn patterns(patterns: Vec<Vec<Bit>>) -> Vec<BitPattern> {
    patterns.into_iter().map(BitPattern::new).collect()
}

/// A bit of an operand's value.
#[derive(Clone, Copy)]
enum ValueBit {
    Constant(bool),
    /// Index in the raw value.
    Field(usize),
}

/// Whether two values can be equal. Each comes with a pattern for its raw bits.
fn can_be_equal(a: (&[ValueBit], &BitPattern), b: (&[ValueBit], &BitPattern)) -> bool {
    // Bits that must be equal get the same group. The first two are the
    // constants 0 and 1, then come the raw bits of both values.
    let mut groups: Vec<usize> = (0..2 + a.1.len() + b.1.len()).collect();
    let bit = |(value, raw): (&[ValueBit], &BitPattern), first: usize, at: usize| match value[at] {
        ValueBit::Constant(bit) => usize::from(bit),
        ValueBit::Field(index) => match raw.bits[raw.len() - 1 - index] {
            Bit::Low => 0,
            Bit::High => 1,
            _ => first + index,
        },
    };
    for at in 0..a.0.len() {
        let old = groups[bit(a, 2, at)];
        let new = groups[bit(b, 2 + a.1.len(), at)];
        for group in groups.iter_mut().filter(|group| **group == old) {
            *group = new;
        }
    }
    groups[0] != groups[1]
}

/// What is left of `from` without `remove`.
fn subtract(from: Vec<BitPattern>, remove: &[BitPattern]) -> Vec<BitPattern> {
    remove.iter().fold(from, |rest, pattern| {
        rest.iter().flat_map(|r| r.cube_subtract(pattern)).collect()
    })
}

/// The part that each pair of patterns shares, for pairs that share one.
fn overlaps(a: &[BitPattern], b: &[BitPattern]) -> impl Iterator<Item = BitPattern> {
    a.iter()
        .flat_map(move |a| b.iter().map(move |b| (a, b)))
        .filter_map(|(a, b)| common_pattern(&a.bits, &b.bits))
        .map(BitPattern::new)
}

fn common(a: &[BitPattern], b: &[BitPattern]) -> Option<BitPattern> {
    overlaps(a, b).next()
}

/// Like [`common`], for patterns that also match words in which fields of
/// `encoding` are equal that must differ.
fn common_encoding(
    encoding: &InstructionForm,
    a: &[BitPattern],
    b: &[BitPattern],
) -> Option<BitPattern> {
    overlaps(a, b).find_map(|both| {
        let different = encoding.keep_fields_different(vec![both.bits]);
        different.into_iter().next().map(BitPattern::new)
    })
}

fn intersect(a: &[BitPattern], b: &[BitPattern]) -> Vec<BitPattern> {
    let unique: HashSet<_> = overlaps(a, b).collect();
    unique.into_iter().collect()
}

fn is_concrete(pattern: &BitPattern) -> bool {
    pattern.bits.iter().all(Bit::is_concrete)
}
