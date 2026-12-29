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
//! vector ELEMENT COUNT | ALIGN       only for Arm
//! fact NAME | VALUE
//! ```
//!
//! WHERE is `reg NAME` or `stack OFFSET`, after `ref` for a word reached
//! through a pointer. `s12a4` is a structure of 12 bytes aligned to 4.
use isa_abi::{
    Abi,
    call::{Location, Passing, Value},
    data::{Layout, VectorAlignment},
    elf::{AddendStorage, Bits, ByteOrder, Formula, Patch, Range, Relocation, RelocationError},
    registers::{Preservation, ReturnAddress},
};
use isa_spec::{isa_specification::ISA, machine::Endianness};

const ILP32: &str = include_str!("data/ilp32.txt");
const AAPCS32: &str = include_str!("data/aapcs32.txt");
/// Without the kinds of records that `scripts/abi-fixtures.py` cannot get.
const LANAI: &str = include_str!("data/lanai.txt");

fn targets() -> [(Abi, ISA, &'static str); 3] {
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
        (isa_lanai::abi::abi(), isa_lanai::definitions::isa(), LANAI),
    ]
}

/// The `|`-separated fields of each record of one kind.
fn records<'a>(data: &'a str, kind: &str) -> Vec<Vec<&'a str>> {
    let found: Vec<_> = data
        .lines()
        .filter_map(|line| line.strip_prefix(kind)?.strip_prefix(' '))
        .map(|line| line.split('|').map(str::trim).collect())
        .collect();
    let is_missing = ["call", "preserved"].contains(&kind) && data == LANAI;
    assert_eq!(found.is_empty(), is_missing, "{kind} records");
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
    // Lanai's are in `LanaiRegisterInfo::getReservedRegs`.
    let lanai = &["r0", "r1", "pc", "sp", "rr1", "rr2", "rca"];
    let expected = [&["zero", "sp", "gp", "tp"][..], &["sp", "pc"], lanai];
    for ((abi, ..), expected) in targets().iter().zip(expected) {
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

/// Clang does not follow the document for RISC-V, and there is none for Lanai.
#[test]
fn vectors_match_clang_on_arm() {
    let data = isa_arm::abi::aapcs32().data;
    let records = records(AAPCS32, "vector");
    for record in records {
        let (element, count) = record[0].split_once(' ').unwrap();
        let element = match element {
            "char" => Layout::natural(1),
            "short" => data.short,
            "int" => data.int,
            "long_long" => data.long_long,
            "float" => data.float,
            "double" => data.double,
            other => panic!("unknown type {other}"),
        };
        let found = data.vectors.of(element, count.parse().unwrap());
        assert_eq!(found.to_string(), record[1], "{}", record[0]);
    }
}

#[test]
fn refuses_wrong_limits_for_vectors() {
    for limit in [0, 6, 16] {
        let mut abi = isa_arm::abi::aapcs32();
        abi.data.vectors = VectorAlignment::Size { limit };
        assert!(abi.validate(&isa_arm::definitions::isa()).is_err());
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
    // LLD has no Lanai target.
    for (abi, _, data) in targets().into_iter().filter(|(.., data)| *data != LANAI) {
        let mut untested: Vec<_> = abi.elf.relocations.iter().map(|r| &r.name).collect();
        for record in records(data, "reloc") {
            let (name, value) = record[0].split_once(' ').unwrap();
            let (before, after) = record[1].split_once(' ').unwrap();
            let relocation = abi.elf.relocation(name).unwrap();
            let mut place = bytes(before);
            assert_eq!(place.len(), relocation.size(), "{name}");
            relocation
                .apply(value.parse().unwrap(), Endianness::Little, &mut place)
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
            let result = relocation.apply(value, Endianness::Little, &mut place);
            assert_eq!(result, Err(RelocationError::OutOfRange), "{name} {value}");
        }
        let result = relocation.apply(step / 2, Endianness::Little, &mut place);
        assert_eq!(result, Err(RelocationError::Misaligned), "{name}");
        assert_eq!(place, [0xa5; 4], "a failed relocation changes nothing");
        for value in [reach - step, -reach] {
            let result = relocation.apply(value, Endianness::Little, &mut place);
            assert_eq!(result, Ok(()), "{name}");
        }
    }
}

#[test]
fn big_endian_patches_and_sizes() {
    let r8 = Relocation::data("DATA8", 1, Formula::Absolute, 1);
    let r16 = Relocation::data("DATA16", 2, Formula::Absolute, 2);
    let r32 = Relocation::data("DATA32", 3, Formula::Absolute, 4);
    assert_eq!(r8.range, Range::SignedOrUnsigned(8));
    assert_eq!(r16.range, Range::SignedOrUnsigned(16));
    assert_eq!(r32.range, Range::Wrapping);
    for r in [&r8, &r16, &r32] {
        assert_eq!(r.byte_order, ByteOrder::Data);
    }

    let instruction = |name: &str, number, range, alignment, patches| Relocation {
        name: name.into(),
        number,
        formula: Formula::PcRelative,
        byte_order: ByteOrder::Instruction,
        range,
        alignment,
        patches,
        operator: None,
    };
    let insn16 = instruction(
        "INSN16",
        4,
        Range::Signed(10),
        2,
        vec![Patch::new(0, 2, vec![Bits::new(1, 2, 9)])],
    );
    let insn32 = instruction(
        "INSN32",
        5,
        Range::Signed(18),
        4,
        vec![Patch::new(0, 4, vec![Bits::new(2, 0, 16)])],
    );
    let mixed = instruction(
        "MIXED",
        6,
        Range::Wrapping,
        1,
        vec![
            Patch::new(0, 4, vec![Bits::new(16, 0, 16)]),
            Patch::new(4, 2, vec![Bits::new(0, 0, 16)]),
        ],
    );

    for (reloc, value, before, after) in [
        (&r8, 0x7f, vec![0x00], vec![0x7f]),
        (&r8, -1, vec![0x00], vec![0xff]),
        (&r16, 0x1234, vec![0xa5; 2], vec![0x12, 0x34]),
        (&r16, -2, vec![0xa5; 2], vec![0xff, 0xfe]),
        (
            &r32,
            0x1234_5678,
            vec![0xa5; 4],
            vec![0x12, 0x34, 0x56, 0x78],
        ),
        (&insn16, 0x015a, vec![0xab, 0xc3], vec![0xaa, 0xb7]),
        (
            &insn32,
            -0x0014,
            vec![0x9c, 0x01, 0xde, 0xad],
            vec![0x9c, 0x01, 0xff, 0xfb],
        ),
        (
            &mixed,
            0xabcd_ef01,
            vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
            vec![0x11, 0x22, 0xab, 0xcd, 0xef, 0x01],
        ),
    ] {
        assert_eq!(reloc.size(), before.len(), "{}", reloc.name);
        let mut place = before;
        reloc.apply(value, Endianness::Big, &mut place).unwrap();
        assert_eq!(place, after, "{} {value:#x}", reloc.name);
    }

    let mut abi = isa_riscv::abi::ilp32();
    abi.elf.relocations = vec![r8, r16, r32, insn16, insn32, mixed];
    assert_eq!(abi.validate(&isa_riscv::definitions::isa()), Ok(()));
}

#[test]
fn relocation_ranges_and_error_atomicity() {
    let cases = [
        (
            Range::Wrapping,
            1,
            vec![i64::MIN, -1, 0, 1, i64::MAX],
            vec![],
        ),
        (Range::Signed(1), 1, vec![-1, 0], vec![-2, 1]),
        (Range::Unsigned(1), 1, vec![0, 1], vec![-1, 2]),
        (Range::SignedOrUnsigned(1), 1, vec![-1, 1], vec![-2, 2]),
        (Range::Signed(8), 1, vec![-128, 127], vec![-129, 128]),
        (Range::Unsigned(8), 1, vec![0, 255], vec![-1, 256]),
        (
            Range::SignedOrUnsigned(8),
            1,
            vec![-128, 255],
            vec![-129, 256],
        ),
        (
            Range::Signed(16),
            2,
            vec![-32768, 32767],
            vec![-32769, 32768],
        ),
        (Range::Unsigned(16), 2, vec![0, 65535], vec![-1, 65536]),
        (
            Range::SignedOrUnsigned(16),
            2,
            vec![-32768, 65535],
            vec![-32769, 65536],
        ),
        (
            Range::Signed(63),
            4,
            vec![-(1i64 << 62), (1i64 << 62) - 1],
            vec![-(1i64 << 62) - 1, 1i64 << 62],
        ),
        (Range::Unsigned(63), 4, vec![0, i64::MAX], vec![-1]),
        (
            Range::SignedOrUnsigned(63),
            4,
            vec![-(1i64 << 62), i64::MAX],
            vec![-(1i64 << 62) - 1],
        ),
    ];
    for (range, size, accepted, rejected) in cases {
        let relocation = Relocation {
            range,
            ..Relocation::data("TEST", 1, Formula::Absolute, size)
        };
        let initial = vec![0xa5; usize::from(size)];
        for value in rejected {
            let mut place = initial.clone();
            assert_eq!(
                relocation.apply(value, Endianness::Big, &mut place),
                Err(RelocationError::OutOfRange),
                "{range:?} accepted {value}"
            );
            assert_eq!(place, initial, "{range:?} modified bytes on error");
        }
        for value in accepted {
            let mut place = initial.clone();
            assert_eq!(
                relocation.apply(value, Endianness::Big, &mut place),
                Ok(()),
                "{range:?} rejected {value}"
            );
        }
    }
}

/// An empty structure is ignored, so its alignment does not skip a register.
#[test]
fn empty_aggregates_take_no_place() {
    let abi = isa_arm::abi::aapcs32();
    let word = Value::scalar(Layout::natural(4));
    let empty = Value::aggregate(Layout { size: 0, align: 8 });
    let assigned = abi.assign(None, &[word, empty, word, word, word, empty, word]);
    let register = |index: usize| Location::Register(abi.call.arguments[index]);
    let places = [
        vec![register(0)],
        vec![],
        vec![register(1)],
        vec![register(2)],
    ];
    let rest = [vec![register(3)], vec![], vec![Location::Stack(0)]];
    let expected = places.into_iter().chain(rest).map(Passing::Direct);
    assert_eq!(assigned.arguments, expected.collect::<Vec<_>>());
}

/// Lanai's rule, on RISC-V's eight argument registers.
#[test]
fn spilled_aggregates_become_pointers() {
    let mut abi = isa_riscv::abi::ilp32();
    abi.call.spilled_aggregates_by_reference = true;
    abi.call.split_arguments = false;
    let word = Value::scalar(Layout::natural(4));
    let pair = Value::aggregate(Layout { size: 8, align: 4 });
    let empty = Value::aggregate(Layout { size: 0, align: 1 });
    let assign = |words: usize, value| {
        let arguments = [vec![word; words], vec![value, word]].concat();
        let assigned = abi.assign(None, &arguments);
        (assigned.arguments[words..].to_vec(), assigned.stack_size)
    };
    let register = |index: usize| Location::Register(abi.call.arguments[index]);
    let stack = |offset| Passing::Direct(vec![Location::Stack(offset)]);
    let direct = Passing::Direct(vec![register(6), register(7)]);
    assert_eq!(assign(6, pair), (vec![direct, stack(0)], 4));
    let pointer = Passing::Indirect(Location::Stack(0));
    // The last register stays unused, for the next argument too.
    assert_eq!(assign(7, pair), (vec![pointer, stack(4)], 8));
    assert_eq!(
        assign(8, empty),
        (vec![Passing::Direct(vec![]), stack(0)], 4)
    );

    // A callee cannot know that a variadic pair would have fit.
    let pointer = Passing::Indirect(register(0));
    assert_eq!(assign(0, pair.variadic()).0[0], pointer);
    let nothing = Passing::Direct(vec![]);
    assert_eq!(assign(0, empty.variadic()).0[0], nothing);

    // The rule for all aggregates leaves the registers to later arguments.
    abi.call.aggregates_by_reference = true;
    let assigned = abi.assign(
        None,
        &[
            [word; 6].as_slice(),
            &[Value::aggregate(Layout::natural(16)), word],
        ]
        .concat(),
    );
    let last = [register(6), register(7)];
    let expected = [Passing::Indirect(last[0]), Passing::Direct(vec![last[1]])];
    assert_eq!(assigned.arguments[6..], expected);
}

#[test]
fn stack_arguments_are_above_a_pushed_return_address() {
    let cases = [(-8, 0), (-4, 0), (0, 4), (8, 12)];
    for (offset, pushed) in cases {
        assert_eq!(ReturnAddress::Stack { offset }.pushed_bytes(), pushed);
    }
    let register = isa_riscv::abi::ilp32().registers.return_address;
    assert_eq!(register.pushed_bytes(), 0);
}

#[test]
fn stack_return_address_requires_word_alignment() {
    let isa = isa_riscv::definitions::isa();
    for offset in [-8, -4, 0, 4, 16] {
        let mut abi = isa_riscv::abi::ilp32();
        abi.registers.return_address = ReturnAddress::Stack { offset };
        assert_eq!(abi.validate(&isa), Ok(()), "offset {offset}");
    }
    for offset in [-3, -2, -1, 1, 2, 3, 5] {
        let mut abi = isa_riscv::abi::ilp32();
        abi.registers.return_address = ReturnAddress::Stack { offset };
        assert!(abi.validate(&isa).is_err(), "accepted offset {offset}");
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
    reject("allocatable constant register", &|a| {
        a.registers
            .constants
            .push((a.registers.roles[5].register, 1));
    });
    reject("two constant values", &|a| {
        a.registers
            .constants
            .push((a.registers.roles[0].register, 1));
    });
    reject("callee-saved return address", &|a| {
        a.registers.roles[1].preservation = Preservation::Callee;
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
    reject("unaligned red zone", &|a| a.call.red_zone = 4);
    reject("overlapping relocation fields", &|a| {
        a.elf.relocations[1].patches[0].bits[0].field_low = 7;
    });
    reject("duplicate relocation", &|a| {
        a.elf.relocations[1].number = 1;
    });
    reject("patch size 3", &|a| {
        a.elf.relocations[0].patches[0] = Patch::new(0, 3, vec![Bits::new(0, 0, 8)]);
    });
    reject("field outside 2-byte patch", &|a| {
        a.elf.relocations[0].patches[0] = Patch::new(0, 2, vec![Bits::new(0, 8, 9)]);
    });
    reject("field outside 1-byte patch", &|a| {
        a.elf.relocations[0].patches[0] = Patch::new(0, 1, vec![Bits::new(0, 8, 1)]);
    });
    reject("overlapping patches of different sizes", &|a| {
        a.elf.relocations[0]
            .patches
            .push(Patch::new(2, 2, vec![Bits::new(0, 0, 16)]));
    });
    reject("overlapping patches reversed", &|a| {
        a.elf.relocations[0].patches = vec![
            Patch::new(2, 2, vec![Bits::new(0, 0, 16)]),
            Patch::new(0, 4, vec![Bits::new(0, 0, 32)]),
        ];
    });
    reject("invalid range width", &|a| {
        a.elf.relocations[0].range = Range::Unsigned(0);
    });
    // A different ISA has different registers.
    let abi = isa_riscv::abi::ilp32();
    assert!(abi.validate(&isa_arm::definitions::isa()).is_err());
}
