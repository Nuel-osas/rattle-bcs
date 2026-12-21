//! `cargo run --release -p bcs-lab --bin spec`: test the spec itself.
//!
//! Writes Sui's type list as AnTT types, then hands AnTT real and damaged inputs with the verdict that the
//! official decoders give. Each case is a small theorem, `accepts … ≡ true` or `false`, that holds by computing.
use base64::Engine;
use bcs_core::{validate, Frame};
use bcs_schema::Exact;
use serde_reflection::{
    json_converter::{DeserializationContext, EmptyEnvironment},
    ContainerFormat, Format, FormatHolder, Registry, VariantFormat,
};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

const DIGESTS: &[Exact] = &[Exact {
    name: "Digest",
    bytes: 32,
}];

/// Every shape of BCS, small.
const ZOO: &str = include_str!("zoo.yaml");

fn ty(f: &Format) -> String {
    use Format::*;
    let fields = |fs: &[Format]| pair(fs.iter().map(ty).collect());
    match f {
        Unit => "unit".into(),
        Bool => "bool".into(),
        I8 | U8 => "u 1".into(),
        I16 | U16 => "u 2".into(),
        I32 | U32 => "u 4".into(),
        I64 | U64 => "u 8".into(),
        I128 | U128 => "u 16".into(),
        Str => "text".into(),
        Bytes => "vec (u 1)".into(),
        Tuple(fs) => fields(fs),
        TupleArray { content, size } => format!("array {size} {}", arg(ty(content))),
        Option(f) => format!("option {}", arg(ty(f))),
        Seq(f) => format!("vec {}", arg(ty(f))),
        Map { key, value } => format!("map {} {}", arg(ty(key)), arg(ty(value))),
        TypeName(n) => n.clone(),
        Char | F32 | F64 | Variable(_) => panic!("BCS has no such type: {f:?}"),
    }
}
fn arg(s: String) -> String {
    if s.contains(' ') {
        format!("({s})")
    } else {
        s
    }
}
fn pair(mut fs: Vec<String>) -> String {
    let Some(last) = fs.pop() else {
        return "unit".into();
    };
    fs.into_iter()
        .rev()
        .fold(last, |rest, f| format!("both {} {}", arg(f), arg(rest)))
}

fn container(f: &ContainerFormat) -> String {
    match f {
        ContainerFormat::UnitStruct => "unit".into(),
        ContainerFormat::NewTypeStruct(f) => ty(f),
        ContainerFormat::TupleStruct(fs) => pair(fs.iter().map(ty).collect()),
        ContainerFormat::Struct(fs) => pair(fs.iter().map(|f| ty(&f.value)).collect()),
        ContainerFormat::Enum(vs) => {
            let count = vs.keys().last().map_or(0, |last| last + 1);
            let mut out = String::from("enum (");
            for tag in 0..count {
                // A tag that is skipped is a variant with no values.
                let Some(v) = vs.get(&tag) else {
                    out += "or (enum end) (";
                    continue;
                };
                let body = match &v.value {
                    VariantFormat::Unit => "unit".into(),
                    VariantFormat::NewType(f) => ty(f),
                    VariantFormat::Tuple(fs) => pair(fs.iter().map(ty).collect()),
                    VariantFormat::Struct(fs) => pair(fs.iter().map(|f| ty(&f.value)).collect()),
                    VariantFormat::Variable(_) => panic!("untraced variant"),
                };
                write!(out, "or {} (", arg(body)).unwrap();
            }
            (out + "end" + &")".repeat(count as usize + 1)).replace("(end)", "end")
        }
    }
}

/// The types that `root` is made of.
fn reachable(reg: &Registry, root: &str) -> Registry {
    let (mut out, mut todo) = (Registry::new(), vec![root.to_string()]);
    while let Some(n) = todo.pop() {
        if out.contains_key(&n) {
            continue;
        }
        reg[&n]
            .visit(&mut |f| {
                if let Format::TypeName(n) = f {
                    todo.push(n.clone())
                }
                Ok(())
            })
            .unwrap();
        out.insert(n.clone(), reg[&n].clone());
    }
    out
}

fn module(reg: &Registry, exact: &[Exact], head: &str) -> String {
    let mut s = format!("{head}\nfrom Prim.Native.Nat use suc, zero, ℕ\nfrom bcs.Types use Ty, array, bool, both, end, enum, map, name, option, or, sized, text, u, unit, vec\nfrom std.List use List, [], ◌∷◌\n\n");
    for (i, n) in reg.keys().enumerate() {
        writeln!(s, "abbrev pub {n} : Ty\n{n} = name {i}\n").unwrap()
    }
    s += "abbrev bodies : List Ty\nbodies =\n";
    for (n, f) in reg {
        let body = exact
            .iter()
            .find(|e| e.name == n)
            .map_or_else(|| container(f), |e| format!("sized {}", e.bytes));
        writeln!(s, "  -- {n}\n  ({body}) ∷").unwrap();
    }
    s += "  []\n\nabbrev pub pick : List Ty → ℕ → Ty\npick [] i = enum end\npick (t ∷ ts) zero = t\npick (t ∷ ts) (suc i) = pick ts i\n\n-- What each name stands for. A number that names nothing has no values.\nabbrev pub names : ℕ → Ty\nnames = pick bodies\n";
    s
}

fn reference(reg: &Registry, root: &str, b: &[u8]) -> bool {
    let seed = DeserializationContext {
        format: Format::TypeName(root.into()),
        registry: reg,
        environment: &EmptyEnvironment,
    };
    bcs::from_bytes_seed(seed, b).is_ok()
}

/// The words that the engine runs, for AnTT to check against the types.
fn table(reg: &Registry, root: &str, exact: &[Exact]) -> String {
    let (words, calls) = bcs_schema::layout(reg, root, exact).unwrap();
    let place = |n: &str| reg.keys().position(|k| k == n).unwrap();
    let mut s = String::from("abbrev pub words : List ℕ\nwords =\n");
    for line in words.chunks(16) {
        s += "  ";
        for w in line {
            write!(s, "{w} ∷ ").unwrap()
        }
        s += "\n"
    }
    s += "  []\n\n-- Where the recursive types have their blocks.\nabbrev pub calls : List (ℕ × ℕ)\ncalls = ";
    for (n, at) in &calls {
        write!(s, "({} , {at}) ∷ ", place(n)).unwrap()
    }
    s + "[]\n"
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// The bytes of a random value.
fn sample(reg: &Registry, f: &Format, r: &mut Rng, deep: usize, out: &mut Vec<u8>) {
    use Format::*;
    let bytes = |r: &mut Rng, n: usize, out: &mut Vec<u8>| {
        for _ in 0..n {
            let b = r.next() as u8;
            out.push(b)
        }
    };
    let few = |r: &mut Rng| if deep > 5 { 0 } else { r.below(4) };
    match f {
        Unit => {}
        Bool => out.push(r.below(2) as u8),
        I8 | U8 => bytes(r, 1, out),
        I16 | U16 => bytes(r, 2, out),
        I32 | U32 => bytes(r, 4, out),
        I64 | U64 => bytes(r, 8, out),
        I128 | U128 => bytes(r, 16, out),
        Str => {
            let s: String = (0..r.below(4))
                .map(|_| loop {
                    let c = match r.below(4) {
                        0 => r.below(0x80),
                        1 => r.below(0x800),
                        2 => r.below(0x10000),
                        _ => r.below(0x110000),
                    };
                    // Often one of the ends of a range.
                    let ends = [
                        0, 0x7f, 0x80, 0x7ff, 0x800, 0xd7ff, 0xe000, 0xffff, 0x10000, 0x10ffff,
                    ];
                    if let Some(c) = char::from_u32(if r.below(3) == 0 {
                        ends[r.below(ends.len())]
                    } else {
                        c as u32
                    }) {
                        break c;
                    }
                })
                .collect();
            out.extend(bcs::to_bytes(&s).unwrap());
        }
        Bytes => {
            let n = few(r);
            out.push(n as u8);
            bytes(r, n, out)
        }
        Tuple(fs) => fs.iter().for_each(|f| sample(reg, f, r, deep, out)),
        TupleArray { content, size } => (0..*size).for_each(|_| sample(reg, content, r, deep, out)),
        Option(f) => {
            let some = r.below(3) > 0;
            out.push(some as u8);
            if some {
                sample(reg, f, r, deep + 1, out)
            }
        }
        Seq(f) => {
            let n = few(r);
            out.push(n as u8);
            (0..n).for_each(|_| sample(reg, f, r, deep + 1, out))
        }
        Map { key, value } => {
            let mut m = BTreeMap::new();
            for _ in 0..few(r) {
                let (mut k, mut v) = (vec![], vec![]);
                sample(reg, key, r, deep + 1, &mut k);
                sample(reg, value, r, deep + 1, &mut v);
                m.insert(k, v);
            }
            // Now and then in the wrong order, which must be refused.
            let mut m: Vec<_> = m.into_iter().collect();
            if r.below(4) == 0 {
                m.reverse()
            }
            out.push(m.len() as u8);
            for (k, v) in m {
                out.extend(k);
                out.extend(v)
            }
        }
        TypeName(n) => match &reg[n] {
            ContainerFormat::UnitStruct => {}
            ContainerFormat::NewTypeStruct(f) => sample(reg, f, r, deep, out),
            ContainerFormat::TupleStruct(fs) => {
                fs.iter().for_each(|f| sample(reg, f, r, deep, out))
            }
            ContainerFormat::Struct(fs) => {
                fs.iter().for_each(|f| sample(reg, &f.value, r, deep, out))
            }
            ContainerFormat::Enum(vs) => {
                let tag = if deep > 5 { 0 } else { r.below(vs.len()) };
                out.push(tag as u8);
                match &vs[&(tag as u32)].value {
                    VariantFormat::NewType(f) => sample(reg, f, r, deep + 1, out),
                    VariantFormat::Tuple(fs) => {
                        fs.iter().for_each(|f| sample(reg, f, r, deep + 1, out))
                    }
                    VariantFormat::Struct(fs) => fs
                        .iter()
                        .for_each(|f| sample(reg, &f.value, r, deep + 1, out)),
                    _ => {}
                }
            }
        },
        Char | F32 | F64 | Variable(_) => unreachable!(),
    }
}

fn damage(r: &mut Rng, out: &mut Vec<u8>) {
    if out.is_empty() {
        out.push(r.next() as u8);
        return;
    }
    let i = r.below(out.len());
    match r.below(7) {
        0 => out[i] ^= 1 << r.below(8),
        1 => out[i] = r.next() as u8,
        2 => out.truncate(i),
        3 => out.insert(i, r.next() as u8),
        4 => {
            out.remove(i);
        }
        5 => out[i] = r.below(12) as u8,
        // The same number in a longer form, which canonical encoding forbids.
        _ => {
            if out[i] < 0x80 {
                out[i] |= 0x80;
                out.insert(i + 1, 0)
            }
        }
    }
}

type Case = (&'static str, Vec<u8>, bool);

/// One file of cases, as its own library under `target/spec-check`.
fn write_cases(dir: &Path, name: &str, types: &str, cases: &[Case]) {
    let here = dir.join(name);
    std::fs::create_dir_all(here.join("src")).unwrap();
    let up = "../../..";
    std::fs::write(here.join("antt-project.json"), format!(r#"{{"name": "{name}", "mounts": {{"bcs": "{up}/spec", "native": "{up}/toolchain/rattle/antt/lib/native", "std": "{up}/toolchain/rattle/antt/lib"}}, "native-extensions": ["nat"]}}"#)).unwrap();
    let mut s = format!(
        "from bcs use accepts\nfrom std.Bool use false, true\nfrom std.Path use refl, ◌≡◌\n{types}"
    );
    for (i, (root, b, ok)) in cases.iter().enumerate() {
        let list: String = b.iter().map(|b| format!("{b} ∷ ")).collect();
        writeln!(
            s,
            "case_{i} : accepts names 500 {root} ({list}[]) ≡ {ok}\ncase_{i} = refl\n"
        )
        .unwrap();
    }
    std::fs::write(here.join("src/Lib.antt"), s).unwrap();
}

/// A case for the model of the engine: how many turns the Rust loop took, if it accepted.
type Run = (Vec<u8>, Option<usize>);

/// Cases that run the model in Engine.antt on a table, after a proof that the table is right for its type.
/// A valid input must stop at the very turn at which the Rust stops.
fn write_runs(dir: &Path, name: &str, types: &str, root: &str, runs: &[Run], late: usize) {
    write_cases(dir, name, "", &[]);
    let mut s = format!("from bcs.Engine use State, enter, go, steps, stop\nfrom bcs.Fits use describes\nfrom std.Bool use Bool, false, true\nfrom std.Path use refl, ◌≡◌\n{types}\nsame_table : describes words names calls 60 {root} ≡ true\nsame_table = refl\n\nabbrev running : State → Bool\nrunning (go _ _ _ _) = true\nrunning (stop b) = false\n\n");
    for (i, (b, turns)) in runs.iter().enumerate() {
        let list: String = b.iter().map(|b| format!("{b} ∷ ")).collect();
        // Enough for any refused input here: with too few, the case fails.
        let (n, ok) = turns.map_or((6000, false), |t| (t + late, true));
        writeln!(s, "case_{i}_ends : steps words {n} (enter words 0 0 ({list}[]) []) ≡ stop {ok}\ncase_{i}_ends = refl\n").unwrap();
        if ok {
            writeln!(s, "case_{i}_runs : running (steps words {} (enter words 0 0 ({list}[]) [])) ≡ true\ncase_{i}_runs = refl\n", n - 1).unwrap()
        }
    }
    std::fs::write(dir.join(name).join("src/Lib.antt"), s).unwrap();
}

/// How many cases AnTT admits and how many it refuses.
fn check(antt: &Path, dir: &Path) -> [usize; 2] {
    let out = Command::new(antt)
        .args(["report", "src/Lib.antt"])
        .current_dir(dir)
        .output()
        .expect("no antt: the README says how to build it");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{}: {e}\n{}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let mut n = [0; 2];
    for d in report["declarations"].as_array().unwrap() {
        let name = d["name"].as_str().unwrap();
        if name == "same_table" {
            assert_eq!(
                d["status"],
                "admitted",
                "{}: the checker refuses the table",
                dir.display()
            )
        }
        if name.starts_with("case_") {
            n[(d["status"] == "admitted") as usize] += 1
        }
    }
    n
}

fn main() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = here.parent().unwrap();
    let antt = repo.join("toolchain/rattle/antt/target/release/antt");
    let dir = repo.join("target/spec-check");
    let _ = std::fs::remove_dir_all(&dir);
    let mut r = Rng(0x9e3779b97f4a7c15);
    let (mut stack, mut tape) = (vec![Frame::default(); 1024], vec![0u32; 1 << 18]);

    // Sui: every transaction whole, and a damaged copy of it.
    let sui =
        bcs_schema::registry(&std::fs::read_to_string(here.join("data/sui-format.yaml")).unwrap())
            .unwrap();
    let sui = reachable(&sui, "TransactionData");
    std::fs::write(repo.join("spec/src/Sui.antt"), module(&sui, DIGESTS,
        "-- What a Sui transaction is made of: Mysten's own type list, with exact digests.\n-- Written by `cargo run --release -p bcs-lab --bin spec`; don't edit.")).unwrap();
    std::fs::write(repo.join("spec/src/SuiTable.antt"), format!(
        "-- The table that `core` runs for a Sui transaction, as the schema compiler wrote it.\n-- Written by `cargo run --release -p bcs-lab --bin spec`; don't edit.\nfrom Prim.Native.Nat use ℕ\nfrom std.List use List, [], ◌∷◌\n\n{}", table(&sui, "TransactionData", DIGESTS))).unwrap();
    let words = bcs_schema::compile(&sui, "TransactionData", DIGESTS).unwrap();
    let lines: String = words
        .chunks(12)
        .map(|l| {
            format!(
                "    {},\n",
                l.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            )
        })
        .collect();
    std::fs::write(repo.join("sui/src/table.rs"), format!(
        "//! Written by `cargo run --release -p bcs-lab --bin spec`; don't edit.\n\n#[rustfmt::skip]\npub const TABLE: &[u32] = &[\n{lines}];\n")).unwrap();
    let txs: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(here.join("data/txs.json")).unwrap())
            .unwrap();
    let exact = bcs_schema::compile(&sui, "TransactionData", DIGESTS).unwrap();
    let (mut on_sui, mut open): (Vec<Case>, usize) = (vec![], 0);
    for tx in txs.values() {
        let mut b = base64::engine::general_purpose::STANDARD
            .decode(tx)
            .unwrap();
        for whole in [true, false] {
            if !whole {
                damage(&mut r, &mut b)
            }
            let ok = validate(&exact, 0, &b, &mut stack, &mut tape).is_ok();
            // The core's verdict lies between those of the two official decoders.
            assert!(!ok || reference(&sui, "TransactionData", &b));
            assert!(ok || bcs::from_bytes::<sui_sdk_types::Transaction>(&b).is_err());
            assert!(ok || !whole);
            open += (reference(&sui, "TransactionData", &b)
                && bcs::from_bytes::<sui_sdk_types::Transaction>(&b).is_err())
                as usize;
            on_sui.push(("TransactionData", b.clone(), ok));
        }
    }

    // Digests of 31 and 33 bytes. Random damage hardly ever makes one, and the type list alone allows them:
    // Mysten's SDK is what refuses.
    let mut digests = 0;
    for tx in txs.values().take(400) {
        let b = base64::engine::general_purpose::STANDARD
            .decode(tx)
            .unwrap();
        for longer in [true, false] {
            let wrong = (0..b.len()).filter(|&i| b[i] == 32).find_map(|i| {
                let mut c = b.clone();
                if longer {
                    c[i] = 33;
                    c.insert(i + 1, 7)
                } else {
                    c[i] = 31;
                    c.remove(i + 1);
                }
                let only_the_length = reference(&sui, "TransactionData", &c)
                    && bcs::from_bytes::<sui_sdk_types::Transaction>(&c)
                        .is_err_and(|e| e.to_string().contains("length"));
                only_the_length.then_some(c)
            });
            if let Some(c) = wrong {
                assert!(validate(&exact, 0, &c, &mut stack, &mut tape).is_err());
                on_sui.push(("TransactionData", c, false));
                digests += 1;
            }
        }
    }
    println!("{open} inputs where the SDK refuses more than the type list does; the core's verdict is used there");
    println!("{digests} inputs with a digest of the wrong length");

    // The zoo, judged by the official crate.
    let zoo = bcs_schema::registry(ZOO).unwrap();
    let schema = bcs_schema::compile(&zoo, "Everything", &[]).unwrap();
    let mut inputs: Vec<(&'static str, Vec<u8>)> = vec![];
    for i in 0..12_000 {
        let mut b = vec![];
        sample(
            &zoo,
            &Format::TypeName("Everything".into()),
            &mut r,
            0,
            &mut b,
        );
        if i % 3 > 0 {
            damage(&mut r, &mut b)
        }
        inputs.push(("Everything", b));
    }
    // Depth, on both sides of the limit.
    for n in [499, 500, 501] {
        for by in [&[1u8][..], &[2, 1]] {
            let mut b = by.repeat(n - 1);
            b.push(0);
            inputs.push(("Tree", b))
        }
    }
    // Text: every first byte, with each second byte where a rule changes, then as many more as it asks for, or one less.
    for a in 0..=255u8 {
        for b in [0x00, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xff] {
            let more = match a {
                0xe0..=0xef => 1,
                0xf0..=0xff => 2,
                _ => 0,
            };
            for (tail, n) in [
                (0x80, more),
                (0xbf, more),
                (0x80, more.max(1) - 1),
                (0xc0, more),
            ] {
                let mut s = vec![a, b];
                s.resize(2 + n, tail);
                inputs.push(("Everything", [&[1, 1, s.len() as u8][..], &s].concat()));
            }
        }
    }
    let on_zoo: Vec<Case> = inputs
        .into_iter()
        .map(|(root, b)| {
            let ok = reference(&zoo, root, &b);
            if root == "Everything" {
                assert_eq!(ok, validate(&schema, 0, &b, &mut stack, &mut tape).is_ok())
            }
            (root, b, ok)
        })
        .collect();

    let mut libraries = vec![];
    for (name, types, cases) in [
        (
            "sui",
            "from bcs.Sui use TransactionData, names\nfrom std.List use [], ◌∷◌\n\n".to_string(),
            &on_sui,
        ),
        ("zoo", module(&zoo, &[], ""), &on_zoo),
    ] {
        let valid = cases.iter().filter(|c| c.2).count();
        println!(
            "{name}: {valid} valid and {} invalid inputs",
            cases.len() - valid
        );
        for (i, part) in cases.chunks(cases.len().div_ceil(8)).enumerate() {
            let at = format!("{name}{i}");
            write_cases(&dir, &at, &types, part);
            libraries.push((at, part.len(), true));
        }
        // The control: the same question with the wrong answer. All of these must be refused.
        let wrong: Vec<Case> = cases
            .iter()
            .step_by(cases.len() / 200)
            .map(|(t, b, ok)| (*t, b.clone(), !ok))
            .collect();
        let at = format!("{name}_wrong");
        write_cases(&dir, &at, &types, &wrong);
        libraries.push((at, wrong.len(), false));
    }

    // The model of the engine, on the tables that the Rust runs: Sui's, and the zoo's, which has maps, text and recursion.
    let turns = |schema: &[u32], b: &[u8], stack: &mut [Frame], tape: &mut [u32]| {
        (
            b.to_vec(),
            validate(schema, 0, b, stack, tape).ok().map(|u| u.steps),
        )
    };
    let zoo_types = |root: &str| format!("{}\n{}", module(&zoo, &[], ""), table(&zoo, root, &[]));
    let tree = bcs_schema::compile(&zoo, "Tree", &[]).unwrap();
    let sui_runs: Vec<Run> = on_sui
        .iter()
        .step_by(3)
        .map(|c| turns(&exact, &c.1, &mut stack, &mut tape))
        .collect();
    let zoo_runs: Vec<Run> = on_zoo
        .iter()
        .filter(|c| c.0 == "Everything")
        .step_by(5)
        .map(|c| turns(&schema, &c.1, &mut stack, &mut tape))
        .collect();
    let tree_runs: Vec<Run> = on_zoo
        .iter()
        .filter(|c| c.0 == "Tree")
        .map(|c| turns(&tree, &c.1, &mut stack, &mut tape))
        .collect();
    let mut engine_runs = 0;
    for (name, types, root, runs, parts) in [
        ("run_sui", "from bcs.Sui use TransactionData, names\nfrom bcs.SuiTable use calls, words\nfrom std.List use [], ◌∷◌\n".to_string(), "TransactionData", &sui_runs, 8),
        ("run_zoo", zoo_types("Everything"), "Everything", &zoo_runs, 4),
        ("run_tree", zoo_types("Tree"), "Tree", &tree_runs, 1),
    ] {
        let size = |rs: &[Run]| rs.iter().map(|r| 1 + r.1.is_some() as usize).sum::<usize>();
        println!("{name}: {} valid and {} invalid inputs for the model of the engine", size(runs) - runs.len(), 2 * runs.len() - size(runs));
        engine_runs += runs.len();
        for (i, part) in runs.chunks(runs.len().div_ceil(parts)).enumerate() {
            let at = format!("{name}{i}");
            write_runs(&dir, &at, &types, root, part, 0);
            libraries.push((at, size(part), true));
        }
        // The control: one turn late, so every `runs` case must be refused, and with it nothing else.
        let late: Vec<Run> = runs.iter().filter(|r| r.1.is_some()).take(60).cloned().collect();
        let at = format!("{name}_late");
        write_runs(&dir, &at, &types, root, &late, 1);
        libraries.push((at, late.len(), false));
    }

    // Four at a time: each one has threads of its own.
    let next = AtomicUsize::new(0);
    let bad = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some((name, n, expect)) = libraries.get(next.fetch_add(1, Relaxed)) {
                    let t = Instant::now();
                    let [no, yes] = check(&antt, &dir.join(name));
                    let fine = if *expect {
                        yes == *n && no == 0
                    } else {
                        no == *n && yes == if name.ends_with("_late") { *n } else { 0 }
                    };
                    if !fine {
                        bad.fetch_add(1, Relaxed);
                    }
                    println!(
                        "  {name:9} {yes:5} admitted {no:4} refused in {:4.1} s{}{}",
                        t.elapsed().as_secs_f64(),
                        if *expect {
                            ""
                        } else if name.ends_with("_late") {
                            "  (control: half should be refused)"
                        } else {
                            "  (control: all should be refused)"
                        },
                        if fine { "" } else { "  <-- WRONG" }
                    );
                }
            });
        }
    });
    if bad.into_inner() > 0 {
        println!("The spec gave a wrong verdict, or the control failed.");
        std::process::exit(1)
    }
    println!(
        "The spec gives the expected verdict on all {} inputs,",
        on_sui.len() + on_zoo.len()
    );
    println!("and the model of the engine on {engine_runs}, stopping at the same turn as the Rust on every valid one.");
}
