# Changelog

Notable changes to the crates and the proofs. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [0.1.1] - 2026-12-22

### Added

- `bcs_core::Error` says in words what is wrong, and implements `core::error::Error`, so `?` works with it.

### Fixed

- `sui-read` reads base64 that was broken into lines, as `base64` writes it on Linux.
- `sui-read` no longer panics when what reads its output stops early, as `head` does.
- `bcs-schema` wrote a table that accepted wrong bytes for an exact length of 128 or over, and for a vector whose elements take 16 MB or more. It now refuses both.
- `bcs-schema` wrote a table that refused valid lists of a type that holds an empty array of itself.
- `bcs-schema` ignored an exact length for a type that the registry doesn't have, and trusted one for a type that isn't a byte string. Both are now errors.

The table for Sui transactions is unchanged.

## [0.1.0] - 2026-12-21

The first version.

### Added

- `bcs-core`: checks BCS bytes in one pass over a flat table, with no heap, recursion or `unsafe`, and writes an index of offsets.
- `bcs-schema`: compiles a serde-reflection registry, such as Sui's type list, into that table, and refuses what it can't express.
- `bcs-sui`: reads any field of a Sui transaction in place, and computes its digest and the digest that a wallet signs.
- `sui-read`: prints what a transaction says before anyone signs it.
- `spec/`: proofs in AnTT, with no axioms, that every value of a BCS type has exactly one encoding, and that a model of the engine accepts exactly the valid bytes on the real table for Sui transactions.
- `lab/`: comparisons with the official `bcs` crate and Mysten's SDK on 1,500 mainnet transactions and damaged copies of them, and 62 planted mistakes that the checks have to notice.
- CI on x86-64 Linux that runs every check, and tests the published crates with Rust 1.88.

[0.1.1]: https://github.com/Nuel-osas/rattle-bcs/releases/tag/v0.1.1
[0.1.0]: https://github.com/Nuel-osas/rattle-bcs/releases/tag/v0.1.0
