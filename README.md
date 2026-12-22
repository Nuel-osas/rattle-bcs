# rattle-bcs

[![check](https://github.com/Nuel-osas/rattle-bcs/actions/workflows/check.yml/badge.svg)](https://github.com/Nuel-osas/rattle-bcs/actions/workflows/check.yml)
[![license: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![rust: 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](Cargo.toml)
[![proofs: AnTT, no axioms](https://img.shields.io/badge/proofs-AnTT%2C%20no%20axioms-brightgreen.svg)](docs/proof.md)

**A Sui transaction decoder, with a machine-checked proof.**

Every Sui transaction arrives as bytes, in a format called BCS. If two programs read the same bytes differently, a wallet can show one thing and the chain can do another. Tests only cover the inputs that someone tried.

This decoder reads a transaction in one pass, with no heap, no recursion and no `unsafe`. **A model of its engine is proved to accept exactly the valid bytes, for every possible input.** The proof is written in AnTT, the proof language of Anthropic's [Rattle](https://github.com/anthropics/rattle), and assumes no axioms.

> An experiment, as of 2026-12-21. The proof is about a model of the engine. The Rust is tested against that model, not proved, and none of it is compiled with Rattle yet. Don't use it to protect anything.

## Quick start

```sh
cargo run --release -p sui-read < cli/example.txt
```

It shows what a real transaction says, before anyone signs it (addresses shortened here):

```
Transaction  3EuBbyGLNQ86LDCq7Q2aRZAQBsq4MQKkiccW86LjGg9U
To sign      0xe7a2165812d16bd54e73fc5eedb75f959e9779834c0b44e010c73fc3d62d9b56
Sender       0xffd4…f0ad
Gas          up to 0.01 SUI, at 100 MIST per unit
Gas paid by  the sender
…
Commands
  0  call 0xbca0…1fe8::balance_manager::generate_proof_as_owner(input 0)
  1  call 0xbca0…1fe8::pool::cancel_order<0x356a…4f59::wal::WAL, 0xdba3…00e7::usdc::USDC>(input 1, input 0, result 0, input 2, input 3)
```

## Usage

The crates aren't on crates.io yet. Add the library, `bcs-sui`, from this repository:

```toml
[dependencies]
bcs-sui = { git = "https://github.com/Nuel-osas/rattle-bcs", tag = "v0.1.0" }
```

It gives any field in place, with no heap and no `std`:

```rust
let (mut stack, mut tape) = ([bcs_sui::Frame::default(); 64], [0; 1024]);
let tx = bcs_sui::read(&bytes, &mut stack, &mut tape)?;
tx.sender();                       // &[u8; 32], borrowed from `bytes`
if let bcs_sui::Kind::Programmable(p) = tx.kind() {
    p.command(3);                  // found without reading commands 0 to 2
}
```

## How it works

![Sui's type list is compiled into a flat table. The engine follows the table over the bytes, and the reader gives the fields. The proof goes from length numbers to every BCS type, and then to the engine.](docs/architecture.png)

[docs/architecture.html](docs/architecture.html) has the memory design, the measurements and the weak spots. Open it from a clone, since GitHub shows only its source.

## Verification

| Claim | How it is known |
|---|---|
| Each value has exactly one encoding, for every BCS type | Proved |
| The engine accepts exactly the valid bytes, on the real table for Sui transactions | Proved, for a model of its loop |
| The model is the Rust code | Tested: same verdict on 5,721 inputs, and the same number of steps on all 2,236 valid ones |
| The engine agrees with the official `bcs` crate | Tested: no disagreement on over 500,000 damaged transactions |
| The table means the same as the type | Proved for the Sui table. Tested for others: no disagreement with the `bcs` crate on 60,000 random types |
| The reader gives the right fields | Tested: Mysten's own object, rebuilt from the reader, equals what the SDK decodes |
| The checks can fail | Tested: 68 planted mistakes, all noticed |

**The proof found a bug that the tests had missed.** An empty list enters no container, but the engine counted the depth of its elements, so it refused some valid input nested about 500 deep. Over 500,000 damaged transactions hadn't shown it.

[docs/proof.md](docs/proof.md) has the exact statements, what they leave out, and what to read to judge them.

## Reproducing the checks

You need git, Python 3 and Rust. `rust-toolchain.toml` pins the Rust version, and rustup installs it on first use. The proofs need AnTT, built from Rattle at the commit that CI uses:

```sh
git clone --filter=blob:none --no-checkout https://github.com/anthropics/rattle toolchain/rattle
(cd toolchain/rattle && git sparse-checkout set antt && git checkout 3237c1496 && cd antt && cargo build --release -p antt -p antt-core)
./check.sh          # everything, in about four minutes on an M4 Pro
./check.sh quick    # format, lints, tests and proofs
```

The proofs check on a Mac too, but AnTT's authors vouch for its verdicts on x86-64 Linux only. [CI](.github/workflows/check.yml) runs `./check.sh` there on every push and pull request.

## Limitations

- The proof is about a model. Porting `core/` to Rattle would make it about the program, and needs an x86-64 Linux machine for hours.
- The index and the reader are tested, not proved.
- Transactions that validators make, such as a change of epoch, are checked in full but read only as raw bytes.
- Sui's node checks more than the format, such as names and limits on size. None of that is here.

## Repository layout

| Folder | Contents |
|---|---|
| `core/` | The engine: checks bytes against a flat table and writes an index |
| `sui/` | Reads the fields of a Sui transaction through that index |
| `cli/` | `sui-read` |
| `schema/` | Turns Sui's published type list into the table, and refuses what it can't express |
| `spec/` | The rules and the engine's model in AnTT, and the proofs |
| `lab/` | Every comparison and experiment |
| `docs/` | The proof's statements, and the page on the architecture with its picture |
| `toolchain/` | Not tracked: Rattle at `3237c1496`, for AnTT |

## Contributing

Wrong verdicts, misread fields and gaps in the proofs are the most useful reports. [CONTRIBUTING.md](CONTRIBUTING.md) has the setup and the rules, and [SECURITY.md](SECURITY.md) says how to report a flaw privately. Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## License

Apache-2.0, as Sui and Rattle are. See [LICENSE](LICENSE).
