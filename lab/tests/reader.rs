//! The reader against Mysten's SDK: rebuild the SDK's own object from what the reader says, and compare the two.
use bcs_core::Frame;
use bcs_lab::{damage, transactions, Rng, DIGESTS};
use bcs_sui::{Access, Expiration, Id, Input, Kind, Shape, Source, Type, TABLE};
use std::collections::BTreeMap;
use sui_sdk_types as sdk;

struct Memory(Vec<Frame>, Vec<u32>);
impl Memory {
    fn new() -> Self {
        Memory(vec![Frame::default(); 1024], vec![0; 1 << 18])
    }
    fn read<'a>(&'a mut self, b: &'a [u8]) -> Result<bcs_sui::Transaction<'a>, bcs_sui::Error> {
        self.1.fill(0xdddd_dddd); // so that a slot the engine didn't write can't look right by luck
        bcs_sui::read(b, &mut self.0, &mut self.1)
    }
}

fn address(id: &Id) -> sdk::Address {
    sdk::Address::new(*id)
}
fn object(o: bcs_sui::ObjectRef) -> sdk::ObjectReference {
    sdk::ObjectReference::new(address(o.id), o.version, sdk::Digest::new(*o.digest))
}
fn name(s: &str) -> sdk::Identifier {
    sdk::Identifier::new(s).unwrap()
}
fn ty(t: Type) -> sdk::TypeTag {
    use sdk::TypeTag as T;
    match t.shape() {
        Shape::Bool => T::Bool,
        Shape::U8 => T::U8,
        Shape::U16 => T::U16,
        Shape::U32 => T::U32,
        Shape::U64 => T::U64,
        Shape::U128 => T::U128,
        Shape::U256 => T::U256,
        Shape::Address => T::Address,
        Shape::Signer => T::Signer,
        Shape::Vector(t) => T::Vector(Box::new(ty(t))),
        Shape::Struct {
            address: a,
            module,
            name: n,
            types,
        } => T::Struct(Box::new(sdk::StructTag::new(
            address(a),
            name(module),
            name(n),
            types.map(ty).collect(),
        ))),
    }
}
fn argument(a: bcs_sui::Argument) -> sdk::Argument {
    match a {
        bcs_sui::Argument::Gas => sdk::Argument::Gas,
        bcs_sui::Argument::Input(i) => sdk::Argument::Input(i),
        bcs_sui::Argument::Result(i) => sdk::Argument::Result(i),
        bcs_sui::Argument::Nested(i, j) => sdk::Argument::NestedResult(i, j),
    }
}
fn arguments(a: bcs_sui::Arguments) -> Vec<sdk::Argument> {
    a.map(argument).collect()
}
fn blobs(b: bcs_sui::Blobs) -> Vec<Vec<u8>> {
    b.map(<[u8]>::to_vec).collect()
}

fn input(i: Input) -> sdk::Input {
    match i {
        Input::Pure(b) => sdk::Input::Pure(b.to_vec()),
        Input::Owned(o) => sdk::Input::ImmutableOrOwned(object(o)),
        Input::Receiving(o) => sdk::Input::Receiving(object(o)),
        Input::Shared {
            id,
            version,
            access,
        } => sdk::Input::Shared(sdk::SharedInput::new(
            address(id),
            version,
            match access {
                Access::Immutable => sdk::Mutability::Immutable,
                Access::Mutable => sdk::Mutability::Mutable,
                Access::NonExclusiveWrite => sdk::Mutability::NonExclusiveWrite,
            },
        )),
        Input::Withdrawal { amount, coin, from } => {
            sdk::Input::FundsWithdrawal(sdk::FundsWithdrawal::new(
                amount,
                ty(coin),
                match from {
                    Source::Sender => sdk::WithdrawFrom::Sender,
                    Source::Sponsor => sdk::WithdrawFrom::Sponsor,
                    Source::Allowance { funder, allowance } => sdk::WithdrawFrom::SenderAllowance {
                        funder: address(funder),
                        allowance: address(allowance),
                    },
                    Source::Frozen {
                        seized_from,
                        seize_auth,
                    } => sdk::WithdrawFrom::FrozenAddress {
                        seized_from: address(seized_from),
                        seize_auth: address(seize_auth),
                    },
                },
            ))
        }
    }
}
fn command(c: bcs_sui::Command) -> sdk::Command {
    use bcs_sui::Command as C;
    let ids = |d: &[Id]| d.iter().map(address).collect::<Vec<_>>();
    match c {
        C::Call {
            package,
            module,
            function,
            types,
            arguments: a,
        } => sdk::Command::MoveCall(sdk::MoveCall {
            package: address(package),
            module: name(module),
            function: name(function),
            type_arguments: types.map(ty).collect(),
            arguments: arguments(a),
        }),
        C::Transfer { objects, to } => sdk::Command::TransferObjects(sdk::TransferObjects {
            objects: arguments(objects),
            address: argument(to),
        }),
        C::Split { coin, amounts } => sdk::Command::SplitCoins(sdk::SplitCoins {
            coin: argument(coin),
            amounts: arguments(amounts),
        }),
        C::Merge { into, coins } => sdk::Command::MergeCoins(sdk::MergeCoins {
            coin: argument(into),
            coins_to_merge: arguments(coins),
        }),
        C::Publish {
            modules,
            dependencies,
        } => sdk::Command::Publish(sdk::Publish {
            modules: blobs(modules),
            dependencies: ids(dependencies),
        }),
        C::MakeVector { of, items } => sdk::Command::MakeMoveVector(sdk::MakeMoveVector {
            type_: of.map(ty),
            elements: arguments(items),
        }),
        C::Upgrade {
            modules,
            dependencies,
            package,
            ticket,
        } => sdk::Command::Upgrade(sdk::Upgrade {
            modules: blobs(modules),
            dependencies: ids(dependencies),
            package: address(package),
            ticket: argument(ticket),
        }),
    }
}

fn expiration(e: Expiration) -> sdk::TransactionExpiration {
    match e {
        Expiration::None => sdk::TransactionExpiration::None,
        Expiration::Epoch(e) => sdk::TransactionExpiration::Epoch(e),
        Expiration::Valid(v) => {
            let (min_epoch, max_epoch, min_timestamp, max_timestamp) =
                (v.min_epoch, v.max_epoch, v.min_timestamp, v.max_timestamp);
            let (chain, nonce) = (sdk::Digest::new(*v.chain), v.nonce);
            if v.newer {
                let allowed_proposers = v.proposers.map(|p| sdk::AllowedProposers {
                    epoch: p.epoch,
                    proposers: p.indices().collect(),
                });
                sdk::TransactionExpiration::Validity {
                    min_epoch,
                    max_epoch,
                    min_timestamp,
                    max_timestamp,
                    chain,
                    nonce,
                    allowed_proposers,
                }
            } else {
                assert!(v.proposers.is_none());
                sdk::TransactionExpiration::ValidDuring {
                    min_epoch,
                    max_epoch,
                    min_timestamp,
                    max_timestamp,
                    chain,
                    nonce,
                }
            }
        }
    }
}

/// Every field that the reader gives, compared with the SDK's object. The names of the variants seen are counted.
fn same(tx: &bcs_sui::Transaction, t: &sdk::Transaction, seen: &mut BTreeMap<String, u64>) {
    let programmable = |p: bcs_sui::Programmable| sdk::ProgrammableTransaction {
        inputs: p.inputs().map(input).collect(),
        commands: p.commands().map(command).collect(),
    };
    let kind = match tx.kind() {
        Kind::Programmable(p) => sdk::TransactionKind::ProgrammableTransaction(programmable(p)),
        Kind::ProgrammableSystem(p) => {
            sdk::TransactionKind::ProgrammableSystemTransaction(programmable(p))
        }
        // The reader gives these as bytes: the variant's tag, then the rest.
        Kind::System { tag, bytes } => bcs::from_bytes(&[&[tag], bytes].concat()).unwrap(),
    };
    let gas = tx.gas();
    let rebuilt = sdk::Transaction {
        kind,
        sender: address(tx.sender()),
        gas_payment: sdk::GasPayment {
            objects: gas.payment.map(object).collect(),
            owner: address(gas.owner),
            price: gas.price,
            budget: gas.budget,
        },
        expiration: expiration(tx.expiration()),
    };
    assert_eq!(&rebuilt, t);
    assert_eq!(&tx.digest(), t.digest().inner());
    assert_eq!(tx.signing_digest(), t.signing_digest());
    let mut note = |s: String| {
        *seen
            .entry(s.split([' ', '(', '{']).next().unwrap().into())
            .or_default() += 1
    };
    note(format!("{:?}", t.expiration));
    if let Kind::Programmable(p) | Kind::ProgrammableSystem(p) = tx.kind() {
        let (sdk::TransactionKind::ProgrammableTransaction(q)
        | sdk::TransactionKind::ProgrammableSystemTransaction(q)) = &t.kind
        else {
            unreachable!()
        };
        assert!(p.input(q.inputs.len()).is_none() && p.command(q.commands.len()).is_none());
        for (a, b) in p.inputs().zip(&q.inputs) {
            note(format!("{b:?}"));
            if let (Input::Withdrawal { coin, .. }, sdk::Input::FundsWithdrawal(w)) = (a, b) {
                assert_eq!(coin.to_string(), w.coin_type().to_string())
            }
        }
        for (a, b) in p.commands().zip(&q.commands) {
            note(format!("{b:?}"));
            if let (bcs_sui::Command::Call { types, .. }, sdk::Command::MoveCall(m)) = (a, b) {
                assert!(types
                    .map(|t| t.to_string())
                    .eq(m.type_arguments.iter().map(|t| t.to_string())));
            }
        }
    }
}

/// Touch every field, for input that the SDK refuses and so can't confirm. Nothing may panic.
fn walk(tx: &bcs_sui::Transaction) -> usize {
    let gas = tx.gas();
    let mut n = gas.payment.count() + (gas.owner == tx.sender()) as usize;
    if let Expiration::Valid(v) = tx.expiration() {
        n += v.proposers.map_or(0, |p| p.indices().count())
    }
    if let Kind::Programmable(p) | Kind::ProgrammableSystem(p) = tx.kind() {
        n += p
            .inputs()
            .map(|i| {
                if let Input::Withdrawal { coin, .. } = i {
                    coin.to_string().len()
                } else {
                    1
                }
            })
            .sum::<usize>();
        n += p
            .commands()
            .map(|c| match c {
                bcs_sui::Command::Call {
                    types, arguments, ..
                } => types.map(|t| t.to_string().len()).sum::<usize>() + arguments.count(),
                bcs_sui::Command::MakeVector { of, items } => {
                    of.map_or(0, |t| t.to_string().len()) + items.count()
                }
                bcs_sui::Command::Publish {
                    modules,
                    dependencies,
                }
                | bcs_sui::Command::Upgrade {
                    modules,
                    dependencies,
                    ..
                } => modules.count() + dependencies.len(),
                bcs_sui::Command::Transfer { objects: a, .. }
                | bcs_sui::Command::Split { amounts: a, .. }
                | bcs_sui::Command::Merge { coins: a, .. } => a.count(),
            })
            .sum::<usize>();
    }
    n
}

/// A random transaction of the SDK's types: every input, command, argument, type and expiration that a user can make.
struct Make(Rng);
impl Make {
    fn n(&mut self, n: usize) -> usize {
        self.0.below(n)
    }
    fn some<T>(&mut self, max: usize, f: impl Fn(&mut Self) -> T) -> Vec<T> {
        (0..self.n(max + 1)).map(|_| f(self)).collect()
    }
    fn id(&mut self) -> sdk::Address {
        let mut b = [0; 32];
        b.iter_mut().for_each(|b| *b = self.0.number() as u8);
        sdk::Address::new(b)
    }
    fn digest(&mut self) -> sdk::Digest {
        sdk::Digest::new(self.id().into_inner())
    }
    fn name(&mut self) -> sdk::Identifier {
        let n = self.n(128);
        name(&format!("a{}", "_9Zq".repeat(32)[..n].to_owned()))
    }
    fn object(&mut self) -> sdk::ObjectReference {
        sdk::ObjectReference::new(self.id(), self.0.number(), self.digest())
    }
    fn ty(&mut self, deep: usize) -> sdk::TypeTag {
        use sdk::TypeTag as T;
        match self.n(if deep == 0 { 9 } else { 14 }) {
            0 => T::Bool,
            1 => T::U8,
            2 => T::U16,
            3 => T::U32,
            4 => T::U64,
            5 => T::U128,
            6 => T::U256,
            7 => T::Address,
            8 => T::Signer,
            9 | 10 => T::Vector(Box::new(self.ty(deep - 1))),
            _ => T::Struct(Box::new(sdk::StructTag::new(
                self.id(),
                self.name(),
                self.name(),
                self.some(3, |m| m.ty(deep - 1)),
            ))),
        }
    }
    fn argument(&mut self) -> sdk::Argument {
        let (i, j) = (self.0.number() as u16, self.0.number() as u16);
        [
            sdk::Argument::Gas,
            sdk::Argument::Input(i),
            sdk::Argument::Result(i),
            sdk::Argument::NestedResult(i, j),
        ][self.n(4)]
    }
    fn input(&mut self) -> sdk::Input {
        match self.n(5) {
            0 => sdk::Input::Pure(self.some(200, |m| m.0.number() as u8)),
            1 => sdk::Input::ImmutableOrOwned(self.object()),
            2 => sdk::Input::Receiving(self.object()),
            3 => {
                let m = [
                    sdk::Mutability::Immutable,
                    sdk::Mutability::Mutable,
                    sdk::Mutability::NonExclusiveWrite,
                ][self.n(3)];
                sdk::Input::Shared(sdk::SharedInput::new(self.id(), self.0.number(), m))
            }
            _ => {
                let from = match self.n(4) {
                    0 => sdk::WithdrawFrom::Sender,
                    1 => sdk::WithdrawFrom::Sponsor,
                    2 => sdk::WithdrawFrom::SenderAllowance {
                        funder: self.id(),
                        allowance: self.id(),
                    },
                    _ => sdk::WithdrawFrom::FrozenAddress {
                        seized_from: self.id(),
                        seize_auth: self.id(),
                    },
                };
                sdk::Input::FundsWithdrawal(sdk::FundsWithdrawal::new(
                    self.0.number(),
                    self.ty(5),
                    from,
                ))
            }
        }
    }
    fn command(&mut self) -> sdk::Command {
        // Long lists too: the engine keeps an offset for every sixteenth item only.
        let arguments = |m: &mut Self| {
            let max = [3, 70][m.n(2)];
            m.some(max, Self::argument)
        };
        let modules = |m: &mut Self| m.some(4, |m| m.some(300, |m| m.0.number() as u8));
        match self.n(7) {
            0 => sdk::Command::MoveCall(sdk::MoveCall {
                package: self.id(),
                module: self.name(),
                function: self.name(),
                type_arguments: self.some(4, |m| m.ty(5)),
                arguments: arguments(self),
            }),
            1 => sdk::Command::TransferObjects(sdk::TransferObjects {
                objects: arguments(self),
                address: self.argument(),
            }),
            2 => sdk::Command::SplitCoins(sdk::SplitCoins {
                coin: self.argument(),
                amounts: arguments(self),
            }),
            3 => sdk::Command::MergeCoins(sdk::MergeCoins {
                coin: self.argument(),
                coins_to_merge: arguments(self),
            }),
            4 => sdk::Command::Publish(sdk::Publish {
                modules: modules(self),
                dependencies: self.some(5, Self::id),
            }),
            5 => sdk::Command::MakeMoveVector(sdk::MakeMoveVector {
                type_: (self.n(2) == 0).then(|| self.ty(5)),
                elements: arguments(self),
            }),
            _ => sdk::Command::Upgrade(sdk::Upgrade {
                modules: modules(self),
                dependencies: self.some(5, Self::id),
                package: self.id(),
                ticket: self.argument(),
            }),
        }
    }
    fn maybe(&mut self) -> Option<u64> {
        (self.n(2) == 0).then(|| self.0.number())
    }
    fn transaction(&mut self) -> sdk::Transaction {
        let body = sdk::ProgrammableTransaction {
            inputs: self.some(20, Self::input),
            commands: self.some(12, Self::command),
        };
        let (min_epoch, max_epoch, min_timestamp, max_timestamp) =
            (self.maybe(), self.maybe(), self.maybe(), self.maybe());
        let (chain, nonce) = (self.digest(), self.0.number() as u32);
        sdk::Transaction {
            kind: if self.n(8) == 0 {
                sdk::TransactionKind::ProgrammableSystemTransaction(body)
            } else {
                sdk::TransactionKind::ProgrammableTransaction(body)
            },
            sender: self.id(),
            gas_payment: sdk::GasPayment {
                objects: self.some(20, Self::object),
                owner: self.id(),
                price: self.0.number(),
                budget: self.0.number(),
            },
            expiration: match self.n(4) {
                0 => sdk::TransactionExpiration::None,
                1 => sdk::TransactionExpiration::Epoch(self.0.number()),
                2 => sdk::TransactionExpiration::ValidDuring {
                    min_epoch,
                    max_epoch,
                    min_timestamp,
                    max_timestamp,
                    chain,
                    nonce,
                },
                _ => {
                    let allowed_proposers = (self.n(2) == 0).then(|| sdk::AllowedProposers {
                        epoch: self.0.number(),
                        proposers: (0..=self.n(150)).map(|_| self.0.number() as u32).collect(),
                    });
                    sdk::TransactionExpiration::Validity {
                        min_epoch,
                        max_epoch,
                        min_timestamp,
                        max_timestamp,
                        chain,
                        nonce,
                        allowed_proposers,
                    }
                }
            },
        }
    }
}

#[test]
fn the_reader_runs_the_proved_table() {
    let reg = bcs_schema::registry(include_str!("../data/sui-format.yaml")).unwrap();
    assert_eq!(
        TABLE,
        bcs_schema::compile(&reg, "TransactionData", DIGESTS).unwrap()
    );
    // And the table in the theorem is this one, word for word.
    let antt = include_str!("../../spec/src/SuiTable.antt")
        .split("words =")
        .nth(1)
        .unwrap();
    let words: Vec<u32> = antt
        .split("[]")
        .next()
        .unwrap()
        .split('∷')
        .filter_map(|w| w.trim().parse().ok())
        .collect();
    assert_eq!(TABLE, words);
}

#[test]
fn real_transactions_read_as_the_sdk_reads_them() {
    let (mut m, mut seen) = (Memory::new(), BTreeMap::new());
    for (digest, b) in transactions() {
        let tx = m.read(&b).unwrap();
        same(&tx, &bcs::from_bytes(&b).unwrap(), &mut seen);
        assert_eq!(sdk::Digest::new(tx.digest()).to_base58(), digest);
    }
    println!("real: {seen:?}");
}

#[test]
fn random_transactions_of_every_shape_read_back() {
    let (mut m, mut make, mut seen) = (
        Memory::new(),
        Make(Rng(0x9e3779b97f4a7c15)),
        BTreeMap::new(),
    );
    for _ in 0..4000 {
        let t = make.transaction();
        let b = bcs::to_bytes(&t).unwrap();
        same(&m.read(&b).unwrap(), &t, &mut seen);
    }
    println!("random: {seen:?}");
    assert_eq!(seen.len(), 4 + 5 + 7, "{seen:?}");
}

#[test]
fn damaged_transactions_read_as_the_sdk_reads_them() {
    let real = transactions();
    let counts = std::thread::scope(|s| {
        let hs: Vec<_> = (1..=8u64)
            .map(|k| {
                let real = &real;
                s.spawn(move || {
                    let (mut m, mut make, mut seen) = (
                        Memory(vec![Frame::default(); 1024], vec![0; 1 << 15]),
                        Make(Rng(0xd1342543de82ef95 ^ k.wrapping_mul(0x9e3779b97f4a7c15))),
                        BTreeMap::new(),
                    );
                    let (mut buf, mut both, mut ours) = (vec![], 0, 0);
                    for i in 0..12_000 {
                        let made;
                        let src = if i % 3 == 0 {
                            made = bcs::to_bytes(&make.transaction()).unwrap();
                            &made
                        } else {
                            &real[make.n(real.len())].1
                        };
                        let other = &real[make.n(real.len())].1;
                        damage(&mut make.0, src, other, &mut buf);
                        let sdk = bcs::from_bytes::<sdk::Transaction>(&buf);
                        match (m.read(&buf), sdk) {
                            (Ok(tx), Ok(t)) => {
                                same(&tx, &t, &mut seen);
                                both += 1
                            }
                            // Only for what the format allows and the SDK's types don't: a name that isn't a Move name, and an
                            // empty list of proposers.
                            (Ok(tx), Err(e)) => {
                                let e = e.to_string();
                                assert!(
                                    e.starts_with("unable to parse type") || e == "empty vector",
                                    "we accept what the SDK refuses: {e}"
                                );
                                walk(&tx);
                                ours += 1
                            }
                            (Err(e), Ok(_)) => panic!("we refuse what the SDK accepts: {e:?}"),
                            (Err(e), Err(_)) => {
                                assert!(!matches!(e, bcs_sui::Error::Tape | bcs_sui::Error::Stack))
                            }
                        }
                    }
                    (both, ours)
                })
            })
            .collect();
        hs.into_iter()
            .map(|h| h.join().unwrap())
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    });
    println!(
        "damaged: 96000, both accept {}, only the reader accepts {}",
        counts.0, counts.1
    );
    assert!(counts.0 > 5_000 && counts.1 > 0);
}

#[test]
fn deep_types_and_strange_names_are_shown_safely() {
    let mut make = Make(Rng(7));
    let mut t = make.transaction();
    let call = |of, module: &str| {
        sdk::Command::MoveCall(sdk::MoveCall {
            package: sdk::Address::ZERO,
            module: name(module),
            function: name("f"),
            type_arguments: vec![of],
            arguments: vec![],
        })
    };
    // Vectors nested as deep as the format allows, and one deeper.
    let nested = |n: usize| (0..n).fold(sdk::TypeTag::U8, |t, _| sdk::TypeTag::Vector(Box::new(t)));
    let mut encode = |c| {
        t.kind = sdk::TransactionKind::ProgrammableTransaction(sdk::ProgrammableTransaction {
            inputs: vec![],
            commands: vec![c],
        });
        bcs::to_bytes(&t)
    };
    let mut m = Memory::new();
    let deepest = (1..600)
        .take_while(|&n| encode(call(nested(n), "m")).is_ok_and(|b| m.read(&b).is_ok()))
        .last()
        .unwrap();
    assert!(
        encode(call(nested(deepest + 1), "m")).is_err(),
        "the official crate goes deeper than {deepest}"
    );
    let shown = |m: &mut Memory, b: &[u8]| match m.read(b).unwrap().kind() {
        Kind::Programmable(p) => match p.command(0).unwrap() {
            bcs_sui::Command::Call { module, types, .. } => (
                bcs_sui::Name(module).to_string(),
                types.map(|t| t.to_string()).collect::<String>(),
            ),
            _ => unreachable!(),
        },
        _ => unreachable!(),
    };
    let b = encode(call(nested(deepest), "m")).unwrap();
    assert_eq!(
        shown(&mut m, &b),
        (
            "m".into(),
            format!("{}u8{}", "vector<".repeat(deepest), ">".repeat(deepest))
        )
    );
    // A name that would clear the line it is printed on, or look like more than a name.
    let b = encode(call(sdk::TypeTag::U8, "abcdefgh")).unwrap();
    let at = b.windows(8).position(|w| w == b"abcdefgh").unwrap();
    for (raw, want) in [
        (b"\x1b[2K\rabc", "\"\\u{1b}[2K\\rabc\""),
        (b"a::b<c>(", "\"a::b<c>(\""),
    ] {
        let mut b = b.clone();
        b[at..at + 8].copy_from_slice(raw);
        assert_eq!(shown(&mut m, &b).0, want);
    }
}

#[test]
fn hostile_lists_cost_a_few_turns_per_byte() {
    // One-byte arguments and one-byte types are the most work that a byte can ask for.
    let gas = sdk::Command::MergeCoins(sdk::MergeCoins {
        coin: sdk::Argument::Gas,
        coins_to_merge: vec![sdk::Argument::Gas; 100_000],
    });
    let types = sdk::Command::MoveCall(sdk::MoveCall {
        package: sdk::Address::ZERO,
        module: name("m"),
        function: name("f"),
        type_arguments: vec![sdk::TypeTag::U8; 100_000],
        arguments: vec![],
    });
    let mut make = Make(Rng(7));
    for (what, c) in [("arguments", gas), ("types", types)] {
        let mut t = make.transaction();
        t.kind = sdk::TransactionKind::ProgrammableTransaction(sdk::ProgrammableTransaction {
            inputs: vec![],
            commands: vec![c],
        });
        let b = bcs::to_bytes(&t).unwrap();
        let used = bcs_core::validate(
            TABLE,
            0,
            &b,
            &mut [Frame::default(); 1024],
            &mut vec![0; 1 << 18],
        )
        .unwrap();
        let (turns, tape) = (
            used.steps as f64 / b.len() as f64,
            4.0 * used.tape as f64 / b.len() as f64,
        );
        println!(
            "hostile {what}: {} bytes, {turns:.2} turns and {tape:.2} tape bytes per byte",
            b.len()
        );
        assert!(turns < 4.0 && tape < 8.1);
    }
}
