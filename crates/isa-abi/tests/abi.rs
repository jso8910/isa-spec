//! Compares the RISC-V and Arm ABIs with the behavior of Clang and LLD.
//!
//! `scripts/abi-fixtures.py` recorded the reference data, one fact per line:
//!
//! ```text
//! arg TYPES | INDEX WORD | WHERE     one word of one named argument
//! call TYPES | WHERE, WHERE, ...     every word of `g(int, ...)`
//! result TYPE | direct or indirect
//! preserved REGISTER | caller or callee
//! reloc NAME VALUE | BEFORE AFTER    bytes before and after linking
//! number NAME | NUMBER               of a relocation
//! type NAME | SIZE ALIGN
//! fact NAME | VALUE
//! ```
//!
//! WHERE is `reg NAME` or `stack OFFSET`, after `ref` for a word reached
//! through a pointer. `s12a4` is a structure of 12 bytes aligned to 4.
use isa_abi::{
    Abi,
    call::{Location, Passing, Value},
    data::Layout,
    elf::{AddendStorage, RelocationError},
    registers::Preservation,
};
use isa_spec::isa_specification::ISA;

const ILP32: &str = include_str!("data/ilp32.txt");
const AAPCS32: &str = include_str!("data/aapcs32.txt");

fn targets() -> [(Abi, ISA, &'static str); 2] {
    [
        (
            isa_riscv::abi::ilp32(),
            isa_riscv::definitions::isa(),
            ILP32,
        ),
        (
            isa_arm::abi::aapcs32(),
            isa_arm::definitions::isa(),
            AAPCS32,
        ),
    ]
}

/// The `|`-separated fields of each record of one kind.
fn records<'a>(data: &'a str, kind: &str) -> Vec<Vec<&'a str>> {
    let found: Vec<_> = data
        .lines()
        .filter_map(|line| line.strip_prefix(kind)?.strip_prefix(' '))
        .map(|line| line.split('|').map(str::trim).collect())
        .collect();
    assert!(!found.is_empty(), "no {kind} records");
    found
}

fn value(name: &str) -> Value {
    let number = |s: &str| s.parse().unwrap();
    if let Some((size, align)) = name.strip_prefix('s').and_then(|s| s.split_once('a')) {
        return Value::aggregate(Layout {
            size: number(size),
            align: number(align),
        });
    }
    Value::scalar(Layout::natural(number(&name[1..]) / 8))
}

fn show(abi: &Abi, location: Location) -> String {
    match location {
        Location::Register(r) => format!("reg {}", abi.registers.get(r).unwrap().name),
        Location::Stack(offset) => format!("stack {offset}"),
    }
}

#[test]
fn abis_are_consistent_with_their_isas() {
    for (abi, isa, _) in targets() {
        abi.validate(&isa).unwrap();
    }
}

#[test]
fn named_arguments_match_clang() {
    for (abi, _, data) in targets() {
        for record in records(data, "arg") {
            let types: Vec<_> = record[0].split(' ').map(value).collect();
            let (index, word) = record[1].split_once(' ').unwrap();
            let word: usize = word.parse().unwrap();
            let assignment = abi.assign(None, &types);
            let found = match &assignment.arguments[index.parse::<usize>().unwrap()] {
                Passing::Direct(words) => show(&abi, words[word]),
                Passing::Indirect(pointer) => format!("ref {}", show(&abi, *pointer)),
            };
            assert_eq!(found, record[2], "{}: {record:?}", abi.name);
        }
    }
}

#[test]
fn variadic_arguments_match_clang() {
    for (abi, _, data) in targets() {
        for record in records(data, "call") {
            let mut types: Vec<_> = record[0].split(' ').map(value).collect();
            for t in &mut types[1..] {
                *t = t.variadic();
            }
            let mut found = vec![];
            for passing in abi.assign(None, &types).arguments {
                let Passing::Direct(words) = passing else {
                    panic!("{record:?}: scalars are passed directly");
                };
                found.extend(words.into_iter().map(|w| show(&abi, w)));
            }
            assert_eq!(found.join(", "), record[1], "{}: {record:?}", abi.name);
        }
    }
}

#[test]
fn results_match_clang() {
    for (abi, _, data) in targets() {
        let int = value("i32");
        for record in records(data, "result") {
            let assignment = abi.assign(Some(value(record[0])), &[int]);
            let first = Location::Register(abi.call.arguments[0]);
            let second = Location::Register(abi.call.arguments[1]);
            // The address of an indirect result takes the first register.
            let (kind, next) = match assignment.result.unwrap() {
                Passing::Direct(words) => {
                    assert_eq!(words[0], Location::Register(abi.call.results[0]));
                    ("direct", first)
                }
                Passing::Indirect(pointer) => {
                    assert_eq!(pointer, first);
                    ("indirect", second)
                }
            };
            assert_eq!(kind, record[1], "{}: {}", abi.name, record[0]);
            assert_eq!(assignment.arguments, [Passing::Direct(vec![next])]);
        }
        assert_eq!(abi.assign(None, &[]).result, None);
    }
}

#[test]
fn register_preservation_matches_clang() {
    for (abi, _, data) in targets() {
        for record in records(data, "preserved") {
            let role = abi.registers.named(record[0]).unwrap();
            let found = match role.preservation {
                Preservation::Caller => "caller",
                Preservation::Callee => "callee",
                Preservation::Reserved => "reserved",
            };
            assert_eq!(found, record[1], "{}: {}", abi.name, record[0]);
        }
    }
}

/// From the register tables of both documents. Clang has no query for this.
#[test]
fn reserved_registers_match_the_documents() {
    for ((abi, ..), expected) in targets()
        .iter()
        .zip([&["zero", "sp", "gp", "tp"][..], &["sp", "pc"]])
    {
        let found: Vec<_> = abi.registers.with(Preservation::Reserved).collect();
        let names: Vec<_> = found.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, expected, "{}", abi.name);
    }
}

#[test]
fn types_and_elf_header_match_clang() {
    for (abi, _, data) in targets() {
        let d = &abi.data;
        for record in records(data, "type") {
            let layout = match record[0] {
                "short" => d.short,
                "int" => d.int,
                "long" => d.long,
                "long_long" => d.long_long,
                "pointer" => d.pointer,
                "float" => d.float,
                "double" => d.double,
                "long_double" => d.long_double,
                "wchar_t" => d.wchar,
                other => panic!("unknown type {other}"),
            };
            let found = format!("{} {}", layout.size, layout.align);
            assert_eq!(found, record[1], "{}: {}", abi.name, record[0]);
        }
        for record in records(data, "fact") {
            let found = match record[0] {
                "char_signed" => u32::from(d.char_signed),
                "wchar_signed" => u32::from(d.wchar_signed),
                "max_align" => d.max_align,
                "stack_alignment" => abi.stack_alignment,
                "machine" => abi.elf.machine.into(),
                "flags" => abi.elf.flags,
                "addend_in_record" => (abi.elf.addends == AddendStorage::Record).into(),
                other => panic!("unknown fact {other}"),
            };
            assert_eq!(found.to_string(), record[1], "{}: {}", abi.name, record[0]);
        }
    }
}

#[test]
fn relocations_match_lld() {
    let bytes = |hex: &str| -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    };
    for (abi, _, data) in targets() {
        let mut untested: Vec<_> = abi.elf.relocations.iter().map(|r| &r.name).collect();
        for record in records(data, "reloc") {
            let (name, value) = record[0].split_once(' ').unwrap();
            let (before, after) = record[1].split_once(' ').unwrap();
            let relocation = abi.elf.relocation(name).unwrap();
            let mut place = bytes(before);
            assert_eq!(place.len(), relocation.size(), "{name}");
            relocation
                .apply(value.parse().unwrap(), &mut place)
                .unwrap();
            assert_eq!(place, bytes(after), "{name} {value}");
            untested.retain(|n| *n != name);
        }
        for record in records(data, "number") {
            let number = abi.elf.relocation(record[0]).unwrap().number;
            assert_eq!(number.to_string(), record[1], "{}", record[0]);
        }
        assert!(untested.is_empty(), "{untested:?} not covered");
    }
}

#[test]
fn unreachable_targets_are_rejected() {
    let riscv = isa_riscv::abi::ilp32().elf;
    let arm = isa_arm::abi::aapcs32().elf;
    for (elf, name, reach, step) in [
        (&riscv, "R_RISCV_BRANCH", 1 << 12, 2),
        (&riscv, "R_RISCV_JAL", 1 << 20, 2),
        (&arm, "R_ARM_CALL", 1 << 25, 4),
        (&arm, "R_ARM_JUMP24", 1 << 25, 4),
    ] {
        let relocation = elf.relocation(name).unwrap();
        let mut place = [0xa5; 4];
        for value in [reach, -reach - step] {
            let result = relocation.apply(value, &mut place);
            assert_eq!(result, Err(RelocationError::OutOfRange), "{name} {value}");
        }
        let result = relocation.apply(step / 2, &mut place);
        assert_eq!(result, Err(RelocationError::Misaligned), "{name}");
        assert_eq!(place, [0xa5; 4], "a failed relocation changes nothing");
        for value in [reach - step, -reach] {
            assert_eq!(relocation.apply(value, &mut place), Ok(()), "{name}");
        }
    }
}

#[test]
fn inconsistent_abis_are_rejected() {
    let isa = isa_riscv::definitions::isa();
    let reject = |what: &str, change: &dyn Fn(&mut Abi)| {
        let mut abi = isa_riscv::abi::ilp32();
        change(&mut abi);
        assert!(abi.validate(&isa).is_err(), "accepted: {what}");
    };
    reject("missing register", &|a| _ = a.registers.roles.pop());
    reject("duplicate name", &|a| {
        a.registers.roles[5].name = "t1".into();
    });
    reject("two roles", &|a| {
        let role = a.registers.roles[5].clone();
        a.registers.roles[6] = role;
    });
    reject("wrong stack pointer", &|a| {
        a.registers.stack_pointer = a.registers.roles[3].register;
    });
    reject("allocatable stack pointer", &|a| {
        a.registers.roles[2].preservation = Preservation::Caller;
    });
    reject("callee-saved argument", &|a| {
        a.registers.roles[10].preservation = Preservation::Callee;
    });
    reject("repeated argument register", &|a| {
        a.call.arguments[1] = a.call.arguments[0];
    });
    reject("result too large", &|a| a.call.max_direct_aggregate = 12);
    reject("odd stack alignment", &|a| a.stack_alignment = 12);
    reject("overaligned argument", &|a| {
        a.call.max_stack_argument_alignment = 32;
    });
    reject("overlapping relocation fields", &|a| {
        a.elf.relocations[1].patches[0].bits[0].field_low = 7;
    });
    reject("duplicate relocation", &|a| {
        a.elf.relocations[1].number = 1;
    });
    // A different ISA has different registers.
    let abi = isa_riscv::abi::ilp32();
    assert!(abi.validate(&isa_arm::definitions::isa()).is_err());
}
