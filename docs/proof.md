# What is proved, what is tested, and how to judge it

`./check.sh` runs everything on this page.

## What is proved

For any types, recursive or not, and any limit on depth ([`spec/src/Lib.antt`](../spec/src/Lib.antt)):

1. `round_trip`: decoding undoes encoding.
2. `one_form`: whatever decodes is the value's own encoding, to the byte.
3. `same_bytes` and `same_value`: two byte strings never mean one value, and two values never share their bytes.
4. `accepts_iff`: a validator that follows the spec says yes exactly to the encodings of values.
5. `engine_right`: for any table that the checker `describes` accepts for a type, and any input of bytes, the engine's loop stops, and it says yes exactly when the spec does.
6. `sui_engine_right`: the same for the 1,273-word table that `core` runs for a Sui transaction. The schema compiler isn't trusted: AnTT checks the table that it wrote.

There are no axioms. `lab/recheck.py` has `antt-core`, a second program that never sees the source files, check every finished proof again from nothing. On Linux it uses AnTT's own proved kernel. To judge the claim, read `Ty` and `codec` in `Types.antt`, `Codec` in `Codec.antt`, `encode` in `Uleb.antt`, `write` in `Text.antt`, `step` in `Engine.antt`, and the statements in `Lib.antt`.

`Engine.antt` follows the loop of `core/src/lib.rs` turn by turn: the table's words, the program counter, the frames and when they are left out, the depth, and each check in its order. It leaves out:

- the offsets that the Rust writes on its tape, so nothing is proved about the index or the reader in `sui/`;
- the caller's limits on stack and tape, and the limit of 4 GB on the input: there the Rust gives an error where the model has an answer;
- how a length, a tag and UTF-8 are read: the model uses the spec's own functions;
- how many turns the loop takes: it is proved to stop, not to stop soon.

That the model is the Rust is tested: on 5,721 inputs (1,267 for Sui, the rest for a set of small types with maps, text and recursion) both give the same verdict, and on all 2,236 valid ones they stop at the same turn.

What the proofs can't say is that these rules are the real BCS. For that:

- `Examples.antt` computes the examples of the official crate's README, values included.
- The `spec` binary has AnTT decode 26,046 inputs: the 1,500 real transactions, a damaged copy of each, 800 with a digest one byte too long or short, and 22,246 small ones that cover every type, UTF-8's edges and the depth limit. On 37 of the Sui inputs the SDK refuses more than the type list does, such as an invalid name, and the core's verdict is what the spec is held to.
- 401 of the inputs are asked again with the wrong answer, and AnTT has to refuse them all.

`Sui.antt` is generated from Mysten's type list. That step is tested, not proved.

## What is tested

- **The verdict**: on real and damaged transactions, the engine agrees with the official `bcs` crate every time. Each run makes over 500,000 damaged ones, and about 100,000 of those are still valid.
- **The reader**: Mysten's own `Transaction` object is rebuilt from what the reader says, and has to equal the one that the SDK decodes: 1,500 real transactions, 4,000 random ones that use every kind of input, command and expiration, and 96,000 damaged ones.
- **What the SDK refuses and this accepts** is only names that aren't Move names and an empty list of proposers. The type list allows both.
- **The schema compiler**: 60,000 random types, some of which contain themselves, each with valid and damaged input. The compiled table and the official crate always agree. The reference can't judge maps whose keys are compound types, or count depth in tuple structs, so the test leaves those out.
- **Digests**: all 1,500 match the chain.
- **Cost**: the worst input tried takes 3 turns of the loop and 8 bytes of index per byte. That is a measurement, not a proof.

## Checking the checks

Every rule is broken on purpose, one at a time, and something has to notice.

- `lab/break_the_spec.py` breaks the spec, the model and the checker of tables in 32 ways. 30 are caught by a proof or an example, and two, on which characters text may hold, by the inputs.
- `lab/break_the_code.py` breaks the Rust in 36 ways, 16 in the engine, 14 in the reader and 6 in the schema compiler. All are caught by `cargo test`.

These found real gaps. The first tests let through a bool of 2, an enum tag one past the end and a digest of the wrong length. Later, four breaks in the engine were caught only by the long comparison and not by `cargo test`, because a test didn't ask why the SDK refused an input.

Writing the engine's proof found a bug that over 500,000 damaged transactions had not. An empty list enters no container, but the engine counted the depth of its elements, so it refused some valid input nested about 500 deep. `an_empty_list_costs_no_depth` in `lab/tests/edges.rs` fails on the old engine.

The random types were added later, and found that the schema compiler wrote a wrong table for a list of a type that holds an empty array of itself. Reading the compiler again found two more: an exact length of 128 bytes or over, and elements of 16 MB or over. None of them can happen in Sui's types, and the table for a Sui transaction didn't change.

## Data

- `lab/data/txs.json`: 1,500 public mainnet transactions from Sui's GraphQL endpoint, fetched on 2026-12-21.
- `lab/data/sui-format.yaml`: `crates/sui-types/tests/snapshots/format__sui.yaml.snap` from MystenLabs/sui (Apache-2.0), last changed in `bc3281aa`.
