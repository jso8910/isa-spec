# Claims about expressions

`isa_spec::claim` asks Z3 whether a one-bit expression is true in every state. It knows nothing about instructions, programs or rules.

```rust
use isa_spec::claim::{Answer, Claim};

let is_small = unsigned_less_than(x.clone(), constant(8, 32));
let has_no_high_bits = equal(and_expr(x.clone(), constant(7, 32)), x);
let claim = Claim {
    definitions: &[],
    assumptions: &[is_small],
    conclusion: &has_no_high_bits,
    data_endianness: Endianness::Little,
};
assert_eq!(claim.check(Duration::from_secs(5))?, Answer::AlwaysTrue);
```

A state has any value in every register and any byte at every address. The meaning of an expression is that of [the evaluator](evaluator.md). Alignment is not part of it: a load from any address has a value.

## Answers

| Answer | Meaning |
|---|---|
| `AlwaysTrue` | The conclusion is true whenever all assumptions are, and there is a state in which they are. |
| `Contradiction` | No state makes all assumptions true. This is not a proof, because everything would follow. |
| `Counterexample` | A state in which the assumptions are true and the conclusion is false. It has every register and byte that the expressions read, also in arms of a `Select` that are not taken. |
| `Unknown(Conclusion)` | Z3 could not decide the claim. The reason is the time limit, or what Z3 says. |
| `Unknown(Assumptions)` | The conclusion follows, but Z3 could not decide whether the assumptions contradict each other. This is not a proof either. |

The evaluator replays every state that Z3 finds: a counterexample, and the state in which the assumptions hold. If it gets another value, the answer is an error, `ClaimError::Disagreement`.

The time limit is for the whole call. Z3 can take a moment longer to stop, and translating the claim is never cut short.

## Shared values

An expression is a tree. A value that is used twice is there twice, so sharing at every level makes a tree that is exponentially large. A `Definition` gives a value a name, which has the form of a register. Later definitions, the assumptions and the conclusion can read this register any number of times.

Expressions go to Z3 as they are. `Z3EquivalenceManager` rewrites them first, which can take a time that is exponential in their depth. The functions that walk through one expression call themselves for each level, so name the parts of very deep ones. The number of definitions has no such limit.

`Defined` adds the values of definitions to any state, for the evaluator.

## Errors

A claim that Z3 and the evaluator could understand differently is an error:

- a register that is read with two widths. Z3 would take it for two registers.
- addresses of two widths, which would be two memories
- a name with two different definitions, or one that is used before it is defined. The same definition twice is fine.
- a register number that depends on the state, if definitions have the same identifier width, because it could name one of them

## Tests

`cargo test -p isa-spec claim` covers:

- every operator at eight widths, with registers that only the assumptions fix. The value that the evaluator gives is the only one possible, and any other has a counterexample.
- 600 random claims over 2-bit registers, some of which the state selects. The answers agree with trying all states.
- loads in both byte orders, loads that overlap or wrap around, contradictions, time limits, 10,000 definitions that use each other three times, and every error

What is trusted: Z3 when it says that no state exists, and the translation of expressions, which these tests and those of `Z3EquivalenceManager` compare with the evaluator.
