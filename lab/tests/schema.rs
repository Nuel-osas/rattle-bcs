//! The schema compiler on types that nobody picked: what it writes has to mean what the official `bcs` crate means.
use bcs_core::{validate, Error, Frame};
use bcs_lab::Rng;
use bcs_schema::{compile, Exact};
use serde_reflection::{
    json_converter::{DeserializationContext, EmptyEnvironment},
    ContainerFormat, Format, Named, Registry, VariantFormat,
};

fn below(r: &mut Rng, n: u64) -> u64 {
    (r.number() >> 20) % n
}

/// The reference builds JSON, so it can only judge maps whose keys are one of these.
const KEYS: [Format; 5] = [
    Format::Bool,
    Format::U8,
    Format::U16,
    Format::U64,
    Format::Str,
];

const NAMES: [&str; 4] = ["A", "B", "C", "D"];

/// A type. Names may point anywhere, so some types contain themselves.
fn format(r: &mut Rng, deep: u32) -> Format {
    let inner = |r: &mut Rng| Box::new(format(r, deep + 1));
    match below(r, if deep < 3 { 17 } else { 8 }) {
        0 => Format::Unit,
        1 | 2 => Format::Bool,
        3 => Format::U8,
        4 => Format::U16,
        5 => Format::U64,
        6 => Format::Str,
        7 => Format::Bytes,
        8 | 9 => Format::Option(inner(r)),
        10 | 11 => Format::Seq(inner(r)),
        12 => Format::Map {
            key: Box::new(KEYS[below(r, 5) as usize].clone()),
            value: inner(r),
        },
        13 => Format::Tuple((0..below(r, 4)).map(|_| *inner(r)).collect()),
        14 => Format::TupleArray {
            content: inner(r),
            size: below(r, 4) as usize,
        },
        _ => Format::TypeName(NAMES[below(r, 4) as usize].into()),
    }
}

fn container(r: &mut Rng) -> ContainerFormat {
    let many = |r: &mut Rng| -> Vec<Format> { (0..below(r, 4)).map(|_| format(r, 1)).collect() };
    let named = |fs: Vec<Format>| -> Vec<Named<Format>> {
        let name = |(i, value)| Named {
            name: format!("f{i}"),
            value,
        };
        fs.into_iter().enumerate().map(name).collect()
    };
    match below(r, 6) {
        0 => ContainerFormat::UnitStruct,
        1 => ContainerFormat::NewTypeStruct(Box::new(format(r, 0))),
        // The reference doesn't count these as containers, and would never leave one that holds itself.
        2 => ContainerFormat::TupleStruct((0..below(r, 4)).map(|_| format(r, 3)).collect()),
        3 => ContainerFormat::Struct(named(many(r))),
        _ => ContainerFormat::Enum(
            (0..1 + below(r, 4) as u32)
                .map(|i| {
                    let value = match below(r, 4) {
                        0 => VariantFormat::Unit,
                        1 => VariantFormat::NewType(Box::new(format(r, 1))),
                        2 => VariantFormat::Tuple(many(r)),
                        _ => VariantFormat::Struct(named(many(r))),
                    };
                    let name = format!("V{i}");
                    (i, Named { name, value })
                })
                .collect(),
        ),
    }
}

/// The encoding of some value, or nothing where the type has none that is small.
fn value(r: &mut Rng, reg: &Registry, f: &Format, fuel: &mut u32) -> Option<Vec<u8>> {
    *fuel = fuel.checked_sub(1)?;
    let all = |r: &mut Rng, fs: &[&Format], fuel: &mut u32| -> Option<Vec<u8>> {
        let mut out = vec![];
        for f in fs {
            out.extend(value(r, reg, f, fuel)?)
        }
        Some(out)
    };
    let raw = |r: &mut Rng, n: usize| (0..n).map(|_| r.number() as u8).collect::<Vec<_>>();
    Some(match f {
        Format::Unit => vec![],
        Format::Bool => vec![below(r, 2) as u8],
        Format::U8 => raw(r, 1),
        Format::U16 => raw(r, 2),
        Format::U64 => raw(r, 8),
        Format::Str => [&b"\x00"[..], b"\x01a", b"\x03\xe2\x82\xac"][below(r, 3) as usize].into(),
        Format::Bytes => {
            // Now and then long enough for a length of two bytes.
            let n = [0, 1, 5, 130][below(r, 4) as usize];
            bcs::to_bytes(&raw(r, n)).unwrap()
        }
        Format::Option(f) => match below(r, 2) {
            0 => vec![0],
            _ => [vec![1], value(r, reg, f, fuel)?].concat(),
        },
        Format::Seq(f) => {
            let n = below(r, 4) as usize;
            [vec![n as u8], all(r, &vec![&**f; n], fuel)?].concat()
        }
        Format::Map { key, value: v } => {
            let mut entries = std::collections::BTreeMap::new();
            for _ in 0..below(r, 4) {
                entries.insert(value(r, reg, key, fuel)?, value(r, reg, v, fuel)?);
            }
            let mut out = vec![entries.len() as u8];
            entries
                .into_iter()
                .for_each(|(k, v)| out.extend([k, v].concat()));
            out
        }
        Format::Tuple(fs) => all(r, &fs.iter().collect::<Vec<_>>(), fuel)?,
        Format::TupleArray { content, size } => all(r, &vec![&**content; *size], fuel)?,
        Format::TypeName(n) => {
            let fields = |fs: &[Named<Format>]| -> Vec<Format> {
                fs.iter().map(|f| f.value.clone()).collect()
            };
            let (tag, fs) = match &reg[n] {
                ContainerFormat::UnitStruct => (None, vec![]),
                ContainerFormat::NewTypeStruct(f) => (None, vec![(**f).clone()]),
                ContainerFormat::TupleStruct(fs) => (None, fs.clone()),
                ContainerFormat::Struct(fs) => (None, fields(fs)),
                ContainerFormat::Enum(vs) => {
                    let tag = below(r, vs.len() as u64) as u32;
                    let fs = match &vs[&tag].value {
                        VariantFormat::NewType(f) => vec![(**f).clone()],
                        VariantFormat::Tuple(fs) => fs.clone(),
                        VariantFormat::Struct(fs) => fields(fs),
                        _ => vec![],
                    };
                    (Some(tag as u8), fs)
                }
            };
            let mut out: Vec<u8> = tag.into_iter().collect();
            out.extend(all(r, &fs.iter().collect::<Vec<_>>(), fuel)?);
            out
        }
        other => unreachable!("not made above: {other:?}"),
    })
}

#[test]
fn random_types_mean_what_the_official_crate_means() {
    // The reference calls itself for every level of the input, up to 500 of them.
    let big = std::thread::Builder::new().stack_size(256 << 20);
    big.spawn(compare).unwrap().join().unwrap();
}

fn compare() {
    let mut r = Rng(0x05ee_d0f7_e57a_b1e5);
    let (mut types, mut valid, mut invalid) = (0, 0, 0);
    let (mut stack, mut tape) = (vec![Frame::default(); 2048], vec![0; 1 << 16]);
    while types < 60_000 {
        let reg: Registry = NAMES
            .iter()
            .map(|n| (n.to_string(), container(&mut r)))
            .collect();
        // Refusing a type is allowed. Writing a table that means something else isn't.
        let Ok(table) = compile(&reg, "A", &[]) else {
            continue;
        };
        types += 1;
        for _ in 0..12 {
            let root = Format::TypeName("A".into());
            let Some(good) = value(&mut r, &reg, &root, &mut 300) else {
                continue;
            };
            let mut bad = good.clone();
            match below(&mut r, 4) {
                0 => bad.push(r.number() as u8),
                1 => drop(bad.pop()),
                _ if bad.is_empty() => {}
                _ => {
                    let at = below(&mut r, bad.len() as u64) as usize;
                    bad[at] = [0, 1, 2, 3, 0x80, r.number() as u8][below(&mut r, 6) as usize]
                }
            }
            for (b, made) in [(&good, true), (&bad, false)] {
                let ours = validate(&table, 0, b, &mut stack, &mut tape);
                assert!(!matches!(ours, Err(Error::Tape | Error::Stack)));
                let seed = DeserializationContext {
                    format: root.clone(),
                    registry: &reg,
                    environment: &EmptyEnvironment,
                };
                let theirs = bcs::from_bytes_seed(seed, b);
                assert_eq!(
                    ours.is_ok(),
                    theirs.is_ok(),
                    "{b:?}\n{ours:?} {theirs:?}\n{reg:#?}"
                );
                assert!(!made || ours.is_ok(), "{b:?}\n{ours:?}\n{reg:#?}");
                if ours.is_ok() {
                    valid += 1
                } else {
                    invalid += 1
                }
            }
        }
    }
    println!("{types} types, {valid} valid inputs, {invalid} invalid");
    assert!(valid > 500_000 && invalid > 200_000);
}

fn one(name: &str, f: Format) -> Registry {
    [(
        name.to_string(),
        ContainerFormat::NewTypeStruct(Box::new(f)),
    )]
    .into()
}

/// A table is trusted to mean its type, so what can't be written down exactly has to be refused.
#[test]
fn what_cannot_be_written_exactly_is_refused() {
    let exact = |name, bytes| [Exact { name, bytes }];
    let blob = one("D", Format::Bytes);

    // The length of 128 bytes or more takes two bytes, and the table has room for one.
    let table = compile(&blob, "D", &exact("D", 127)).unwrap();
    let ok = |b: &[u8]| validate(&table, 0, b, &mut [], &mut []).is_ok();
    assert!(ok(&bcs::to_bytes(&vec![7u8; 127]).unwrap()));
    assert!(!ok(&bcs::to_bytes(&vec![7u8; 126]).unwrap()));
    for bytes in [128, 200, 255] {
        assert!(compile(&blob, "D", &exact("D", bytes)).is_err());
    }

    // An exact length for a type that isn't there, or isn't a byte string, is a mistake in the rule.
    assert!(compile(&blob, "D", &exact("Digset", 32)).is_err());
    assert!(compile(&one("D", Format::U64), "D", &exact("D", 32)).is_err());

    // The width of an element has 24 bits.
    let wide = |size| {
        let content = Box::new(Format::U8);
        let list = Format::Seq(Box::new(Format::TupleArray { content, size }));
        compile(&one("V", list), "V", &[])
    };
    let table = wide((1 << 24) - 1).unwrap();
    let mut b = vec![0; 1 << 24];
    b[0] = 1;
    assert!(validate(&table, 0, &b, &mut [], &mut []).is_ok());
    assert!(wide(1 << 24).is_err() && wide((1 << 24) + 1).is_err());
}

/// Found by the random types: `D` holds no `D` at all, so it takes no bytes, but it was counted as taking one.
#[test]
fn an_empty_array_of_itself_takes_no_bytes() {
    let content = Box::new(Format::TypeName("D".into()));
    let mut reg = one("D", Format::TupleArray { content, size: 0 });
    let named = |name: &str, value| Named {
        name: name.into(),
        value,
    };
    let variants = [
        named(
            "V0",
            VariantFormat::NewType(Box::new(Format::TypeName("D".into()))),
        ),
        named("V1", VariantFormat::Unit),
    ];
    reg.insert(
        "C".into(),
        ContainerFormat::Enum((0..).zip(variants).collect()),
    );
    reg.extend(one(
        "L",
        Format::Seq(Box::new(Format::TypeName("C".into()))),
    ));
    let table = compile(&reg, "L", &[]).unwrap();
    let ok = |b: &[u8]| validate(&table, 0, b, &mut [Frame::default(); 4], &mut [0; 8]).is_ok();
    assert!(ok(&[3, 0, 1, 0]) && !ok(&[3, 0, 1]));
}
