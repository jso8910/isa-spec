//! Checks of assembly syntax tables that the tests of each ISA crate share.
//! They panic at the first problem.
pub mod costs;
pub mod execution;
pub mod recording;

use std::collections::HashSet;

use isa_spec::{
    bit::Bit,
    syntax::{OperandNames, ResolvedSyntax},
};
use rand::{RngExt, SeedableRng, rngs::StdRng};

/// Compares a table with records from `scripts/syntax-fixtures.py`, which
/// describes their format. They must cover every form and every alias.
///
/// `known_difference` corrects what the other tool prints for a word, for a
/// reason that the caller explains.
pub fn check_records(
    syntax: &ResolvedSyntax,
    names: &OperandNames,
    records: &str,
    known_difference: impl Fn(u64, &str) -> String,
) {
    let mut untested: HashSet<_> = syntax.forms.iter().map(|f| &f.form.name).collect();
    let mut unused: HashSet<_> = syntax.aliases.iter().map(|a| &a.alias.text).collect();
    for line in records.lines().filter(|line| !line.starts_with('#')) {
        let parts: Vec<_> = line.split(" | ").collect();
        let (&[word, input, printed], plain) = parts.split_first_chunk().expect(line);
        let bits = u64::from_str_radix(word, 16).expect(line);
        let instruction = syntax.decode(bits, 4 * word.len()).expect(line);
        assert_eq!(syntax.encode(&instruction), Ok(bits), "{line}");
        let form = &syntax.forms[instruction.form];
        untested.remove(&form.form.name);

        let text = |tokens| syntax.format_as(tokens, &instruction, names).unwrap();
        let ours = text(&form.text);
        if let [plain] = plain {
            assert_eq!(ours, *plain, "{line}");
        }
        let printed = known_difference(bits, printed);
        assert_eq!(
            syntax.format(&instruction, names).unwrap(),
            printed,
            "{line}"
        );

        // The other tool assembled the input to this word, so it must be one of
        // our spellings of the same word.
        let mut spelled = input == ours;
        for alias in syntax.aliases_of(&instruction) {
            let text = text(&alias.text);
            spelled |= text == input;
            if text == input || text == printed {
                unused.remove(&alias.alias.text);
            }
        }
        assert!(spelled, "no alias prints {line}");
    }
    assert!(untested.is_empty(), "forms not covered: {untested:?}");
    assert!(unused.is_empty(), "aliases not covered: {unused:?}");
}

/// Random encodings of each form, as indexes of [`ResolvedSyntax::forms`] and
/// words. Unlike recorded words, they reach a form through its own patterns.
pub fn random_words(syntax: &ResolvedSyntax, count: usize, mut use_word: impl FnMut(usize, u64)) {
    let mut rng = StdRng::seed_from_u64(1);
    for (index, form) in syntax.forms.iter().enumerate() {
        let patterns = form.incomplete_patterns();
        let mut used = 0;
        while used < count {
            let pattern = &patterns[rng.random_range(0..patterns.len())];
            let word = pattern.bits.iter().fold(0, |word, bit| {
                let set = match bit.is_concrete() {
                    true => *bit == Bit::High,
                    false => rng.random(),
                };
                word << 1 | u64::from(set)
            });
            if form.is_encoding(word) {
                use_word(index, word);
                used += 1;
            }
        }
    }
}

/// Decodes, prints and encodes random words of every form. Each word must have
/// its own text.
pub fn check_round_trip(syntax: &ResolvedSyntax, names: &OperandNames) {
    let mut texts = HashSet::new();
    random_words(syntax, 200, |form, word| {
        let width = syntax.forms[form].pattern.len();
        let instruction = syntax.decode(word, width).unwrap();
        assert_eq!(instruction.form, form, "{word:#x}");
        assert_eq!(syntax.encode(&instruction), Ok(word));
        texts.insert((word, syntax.format(&instruction, names).unwrap()));
    });
    let words: HashSet<_> = texts.iter().map(|(word, _)| word).collect();
    let spellings: HashSet<_> = texts.iter().map(|(_, text)| text).collect();
    assert_eq!((words.len(), spellings.len()), (texts.len(), texts.len()));
}
