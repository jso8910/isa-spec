//! Architecture-neutral instruction specifications.
//!
//! An [`isa_specification::ISA`] gives each instruction its encodings and its
//! [`instruction_semantics::Effect`]s. One description drives decoding,
//! concrete evaluation, access analysis and Z3 equivalence checks.
pub mod bit;
pub mod claim;
pub mod core_definition;
pub mod cost;
pub mod decoded_program;
pub mod effect_analysis;
pub mod evaluator;
pub mod instruction_semantics;
pub mod isa_specification;
pub mod machine;
pub mod semantic_matching;
pub mod syntax;
