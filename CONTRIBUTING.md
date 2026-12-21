# Contributing

Thank you for looking. This is an experiment, and the most useful help is finding where it is wrong.

## What helps most

- A transaction that the engine and the official `bcs` crate judge differently. Open an issue with its bytes in base64.
- A field that `bcs-sui` reads wrongly, compared with Mysten's SDK.
- A theorem that doesn't say what the [README](README.md) or [docs/proof.md](docs/proof.md) claims. Say which one, and what it misses.

If the problem could let a wrong transaction through somewhere that matters, follow [SECURITY.md](SECURITY.md) instead of opening an issue.

## Set up

You need git, Python 3 and Rust. `rust-toolchain.toml` pins Rust 1.93.1, which rustup installs on first use.

The proofs need AnTT, built from Rattle at the commit that CI uses:

```sh
git clone --filter=blob:none --no-checkout https://github.com/anthropics/rattle toolchain/rattle
(cd toolchain/rattle && git sparse-checkout set antt && git checkout 3237c1496 && cd antt && cargo build --release -p antt -p antt-core)
```

## Check a change

```sh
./check.sh quick    # format, lints, tests and proofs: the least for any change to the Rust or the proofs
./check.sh          # everything, in about four minutes on an M4 Pro
```

CI runs `./check.sh` on x86-64 Linux for every pull request, and tests the published crates with the oldest Rust they promise.

A change to the proofs has to leave AnTT's report with no axiom and nothing taken on trust. `check.sh` checks that.

## Generated files

`cargo run --release -p bcs-lab --bin spec` writes `spec/src/Sui.antt`, `spec/src/SuiTable.antt` and `sui/src/table.rs` from Sui's type list in `lab/data/`. Don't edit them by hand: `check.sh` fails when one is out of date.

## Commits and pull requests

- The subject is a lowercase scope, a colon, and what behaviour changed: `core: refuse a length past the end of the input`.
- The body says why, and the alternative you rejected. The diff already says what.
- A pull request says what changed, why, how it was verified, and what is still open. The template asks for each.

By contributing, you agree that your work is under the [Apache-2.0 licence](LICENSE), like the rest of the project.
