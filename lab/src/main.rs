//! `cargo run --release -p bcs-lab`: agreement on real transactions, agreement on damaged ones, then memory and time.
use base64::Engine;
use bcs_core::{validate, Error, Frame, STRIDE};
use bcs_lab::{damage, Rng, DIGESTS};
use blake2::Digest;
use serde_reflection::{
    json_converter::{DeserializationContext, EmptyEnvironment},
    Format, Registry,
};
#[cfg(feature = "count")]
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};
use sui_sdk_types::{Transaction, TransactionKind};

#[cfg(feature = "count")]
struct Counting;
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "count")]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size(), Relaxed);
        PEAK.fetch_max(LIVE.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        System.dealloc(p, l)
    }
}
#[cfg(feature = "count")]
#[global_allocator]
static A: Counting = Counting;

/// The official `bcs` crate, driven by the same registry through someone else's interpreter.
fn reference(reg: &Registry, b: &[u8]) -> Result<(), String> {
    let seed = DeserializationContext {
        format: Format::TypeName("TransactionData".into()),
        registry: reg,
        environment: &EmptyEnvironment,
    };
    bcs::from_bytes_seed(seed, b)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn time(mut f: impl FnMut()) -> f64 {
    let (start, mut runs) = (Instant::now(), 0);
    let mut best = f64::MAX;
    while runs < 5 || start.elapsed() < Duration::from_millis(1500) {
        let t = Instant::now();
        f();
        best = best.min(t.elapsed().as_secs_f64());
        runs += 1;
    }
    best
}

/// Inputs, valid ones, those refused for a digest's length, those only the SDK accepts, and why the SDK refuses the rest.
type Tally = (u64, u64, u64, u64, BTreeMap<String, u64>);

fn main() {
    let here = concat!(env!("CARGO_MANIFEST_DIR"), "/data/");
    let yaml = std::fs::read_to_string(format!("{here}sui-format.yaml")).unwrap();
    let reg = bcs_schema::registry(&yaml).unwrap();
    let raw = bcs_schema::compile(&reg, "TransactionData", &[]).unwrap();
    let exact = bcs_schema::compile(&reg, "TransactionData", DIGESTS).unwrap();
    let txs = bcs_lab::transactions();
    let total: usize = txs.iter().map(|t| t.1.len()).sum();
    println!("schema: {} words, {} bytes", exact.len(), exact.len() * 4);
    println!("input: {} transactions, {total} bytes", txs.len());

    // 1. Real transactions: accepted by everyone, and the tape points at the right bytes.
    let (mut stack, mut tape) = (vec![Frame::default(); 1024], vec![0u32; 1 << 18]);
    let (mut slots, mut deepest, mut worst_steps, mut ptb, mut cmds, mut hashes) =
        (vec![], 0, 0f64, 0, 0, 0);
    for (digest, b) in &txs {
        let u = validate(&exact, 0, b, &mut stack, &mut tape)
            .unwrap_or_else(|e| panic!("{digest}: {e:?}"));
        reference(&reg, b).unwrap();
        let t: Transaction = bcs::from_bytes(b).unwrap();
        slots.push(u.tape * 4);
        deepest = deepest.max(u.frames);
        worst_steps = worst_steps.max((u.steps + u.runs) as f64 / b.len() as f64);
        let sender = tape[0] as usize;
        assert_eq!(&b[sender..sender + 32], t.sender.as_bytes());
        if let TransactionKind::ProgrammableTransaction(p) = &t.kind {
            ptb += 1;
            let (ni, nc) = (p.inputs.len(), p.commands.len());
            let at = |base: usize, n: usize, i: usize| tape[base + 2 * (n - 1 - i)] as usize;
            for (i, x) in p.inputs.iter().enumerate() {
                assert!(b[at(4, ni, i)..].starts_with(&bcs::to_bytes(x).unwrap()));
            }
            for (i, x) in p.commands.iter().enumerate() {
                assert!(b[at(tape[3] as usize, nc, i)..].starts_with(&bcs::to_bytes(x).unwrap()));
                cmds += 1;
            }
        }
        // Hash the bytes we were given, and compare with the digest on chain.
        let h = blake2::Blake2b::<blake2::digest::consts::U32>::new()
            .chain_update(b"TransactionData::")
            .chain_update(b)
            .finalize();
        hashes += (bs58::encode(h).into_string() == *digest) as usize;
    }
    slots.sort();
    println!("real: all accepted by 3 decoders; {ptb} programmable, {cmds} commands and every input found through the tape");
    println!(
        "digest of the raw bytes equals the on-chain digest: {hashes} of {}",
        txs.len()
    );
    println!("tape bytes: median {} p90 {} max {} (stride {STRIDE}); frames: at most {deepest} of {} bytes; steps/byte at most {worst_steps:.3}",
        slots[slots.len() / 2], slots[slots.len() * 9 / 10], slots.last().unwrap(), std::mem::size_of::<Frame>());

    // 2. Damaged transactions: the same verdict as the reference, every time.
    if !cfg!(feature = "count") {
        let secs = std::env::args()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(20);
        let end = Instant::now() + Duration::from_secs(secs);
        let results: Vec<_> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8u64)
                .map(|k| {
                    let (yaml, raw, exact, txs) = (&yaml, &raw, &exact, &txs);
                    s.spawn(move || {
                        let reg = &bcs_schema::registry(yaml).unwrap();
                        let mut r =
                            Rng(0x9e3779b97f4a7c15 ^ (k + 1).wrapping_mul(0xd1342543de82ef95));
                        let (mut stack, mut tape, mut buf) =
                            (vec![Frame::default(); 1024], vec![0u32; 1 << 18], vec![]);
                        let (mut n, mut ok, mut stricter, mut sdk_only, mut why) =
                            (0u64, 0u64, 0u64, 0u64, BTreeMap::<String, u64>::new());
                        while Instant::now() < end {
                            for _ in 0..200 {
                                let (a, o) = (r.below(txs.len()), r.below(txs.len()));
                                damage(&mut r, &txs[a].1, &txs[o].1, &mut buf);
                                let ours = validate(raw, 0, &buf, &mut stack, &mut tape);
                                let theirs = reference(reg, &buf);
                                assert!(!matches!(ours, Err(Error::Tape | Error::Stack)));
                                if ours.is_ok() != theirs.is_ok() {
                                    panic!(
                                        "DISAGREE ours {ours:?} theirs {theirs:?} on {}",
                                        base64::engine::general_purpose::STANDARD.encode(&buf)
                                    )
                                }
                                let strict = validate(exact, 0, &buf, &mut stack, &mut tape);
                                assert!(strict.is_err() || ours.is_ok());
                                let sdk = bcs::from_bytes::<Transaction>(&buf);
                                if strict.is_err() && sdk.is_ok() {
                                    sdk_only += 1;
                                    why.entry("SDK ACCEPTS WHAT WE REJECT".into())
                                        .and_modify(|c| *c += 1)
                                        .or_insert(1);
                                }
                                if let (Ok(_), Err(e)) = (&strict, &sdk) {
                                    *why.entry(e.to_string().chars().take(60).collect())
                                        .or_default() += 1
                                }
                                n += 1;
                                ok += ours.is_ok() as u64;
                                stricter += (ours.is_ok() && strict.is_err()) as u64;
                            }
                        }
                        (n, ok, stricter, sdk_only, why)
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let sum = |f: fn(&Tally) -> u64| results.iter().map(f).sum::<u64>();
        println!(
            "damaged: {} inputs, {} still valid, 0 disagreements with the official bcs crate",
            sum(|r| r.0),
            sum(|r| r.1)
        );
        println!(
            "  accepted by the registry alone but refused with exact digests: {}",
            sum(|r| r.2)
        );
        println!(
            "  refused by us but accepted by Mysten's SDK: {}",
            sum(|r| r.3)
        );
        let mut why = BTreeMap::<String, u64>::new();
        for r in &results {
            for (k, v) in &r.4 {
                *why.entry(k.clone()).or_default() += v
            }
        }
        let mut why: Vec<_> = why.into_iter().collect();
        why.sort_by_key(|w| std::cmp::Reverse(w.1));
        println!(
            "  accepted by us but refused by Mysten's SDK, by its reason: {:?}",
            &why[..why.len().min(6)]
        );
    }

    // 3. Memory and time.
    let tally = |name: &str, f: &mut dyn FnMut(&[u8])| {
        let mut peaks = Vec::with_capacity(txs.len());
        let (c, b) = (CALLS.load(Relaxed), BYTES.load(Relaxed));
        for (_, t) in &txs {
            let live = LIVE.load(Relaxed);
            PEAK.store(live, Relaxed);
            f(t);
            peaks.push(PEAK.load(Relaxed) - live)
        }
        let n = txs.len() as f64;
        let (c, b) = (CALLS.load(Relaxed) - c, BYTES.load(Relaxed) - b);
        peaks.sort();
        println!("heap  {name}: {:.1} allocations and {:.0} bytes per transaction; peak median {} max {}", c as f64 / n, b as f64 / n, peaks[peaks.len() / 2], peaks.last().unwrap());
    };
    let mut core = |b: &[u8]| {
        black_box(validate(&exact, 0, b, &mut stack, &mut tape).unwrap());
    };
    let mut sdk = |b: &[u8]| {
        black_box(bcs::from_bytes::<Transaction>(b).unwrap());
    };
    let hash = |b: &[u8]| {
        black_box(
            blake2::Blake2b::<blake2::digest::consts::U32>::new()
                .chain_update(b"TransactionData::")
                .chain_update(b)
                .finalize(),
        );
    };
    if cfg!(feature = "count") {
        tally("bcs-core", &mut core);
        tally("bcs + sdk types", &mut sdk);
        tally("bcs + sdk types, then digest()", &mut |b| {
            black_box(bcs::from_bytes::<Transaction>(b).unwrap().digest());
        });
    } else {
        let show = |name: &str, f: &mut dyn FnMut(&[u8])| {
            let s = time(|| {
                for (_, t) in &txs {
                    f(t)
                }
            });
            println!(
                "time  {name}: {:.0} ns per transaction, {:.2} GB/s",
                s * 1e9 / txs.len() as f64,
                total as f64 / s / 1e9
            );
        };
        show("bcs-core", &mut core);
        show("bcs + sdk types", &mut sdk);
        show("bcs-core + hash the input", &mut |b| {
            core(b);
            hash(b)
        });
        show("bcs + sdk types + digest()", &mut |b| {
            black_box(bcs::from_bytes::<Transaction>(b).unwrap().digest());
        });
        // Five bytes that claim 2^31 - 1 empty elements.
        let t = Instant::now();
        let r = bcs::from_bytes_seed(
            DeserializationContext {
                format: Format::Seq(Box::new(Format::Bool)),
                registry: &reg,
                environment: &EmptyEnvironment,
            },
            &[0xff, 0xff, 0xff, 0xff, 0x07],
        );
        println!(
            "forged length, bcs: {:?} in {:?}",
            r.map(|_| ()).map_err(|e| e.to_string()),
            t.elapsed()
        );
    }
}
