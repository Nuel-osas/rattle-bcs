//! What a Sui transaction says, read in place: [`read`] checks the bytes with `bcs-core`, and then every field
//! comes straight from the input, with no copy and no heap.
//!
//! ```
//! fn show(bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
//!     let (mut stack, mut tape) = ([bcs_sui::Frame::default(); 64], [0; 1024]);
//!     let tx = bcs_sui::read(bytes, &mut stack, &mut tape)?;
//!     println!("{} pays at most {}", bcs_sui::Hex(tx.gas().owner), tx.gas().budget);
//!     if let bcs_sui::Kind::Programmable(p) = tx.kind() {
//!         let fourth = p.command(3); // found without reading commands 0 to 2
//!         println!("{} commands, and a fourth: {}", p.command_count(), fourth.is_some());
//!     }
//!     Ok(())
//! }
//! assert_eq!(show(&[]).unwrap_err().to_string(), "the input ends too early");
//! ```
//!
//! The answer is about the format only. A name can still be one that Move doesn't allow, and nothing here looks at
//! signatures, balances or objects on chain.
#![no_std]
#![forbid(unsafe_code)]
use bcs_core::validate;
pub use bcs_core::{Error, Frame};
use blake2::{digest::consts::U32, Blake2b, Digest};
use core::fmt;

mod table;
/// The words that the engine runs for a transaction. `sui_engine_right` in `spec/src/Lib.antt` is about these.
pub use table::TABLE;

/// An address, an object's ID, or a digest.
pub type Id = [u8; 32];

/// Checks that `b` is one whole transaction. The caller lends the memory: [`Error::Tape`] and [`Error::Stack`]
/// mean that there wasn't enough of it, and say nothing about the input.
pub fn read<'a>(
    b: &'a [u8],
    stack: &mut [Frame],
    tape: &'a mut [u32],
) -> Result<Transaction<'a>, Error> {
    validate(TABLE, 0, b, stack, tape)?;
    Ok(Transaction { b, tape })
}

/// Reads forward. Every read was checked by the engine; a mistake here would panic, not read other memory.
#[derive(Clone, Copy)]
struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let out = &self.b[self.at..self.at + n];
        self.at += n;
        out
    }
    fn array<const N: usize>(&mut self) -> &'a [u8; N] {
        self.take(N).first_chunk().expect("took N bytes")
    }
    fn byte(&mut self) -> u8 {
        self.array::<1>()[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(*self.array())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(*self.array())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(*self.array())
    }
    fn length(&mut self) -> usize {
        let (mut n, mut shift) = (0, 0);
        loop {
            let byte = self.byte();
            n |= ((byte & 0x7f) as usize) << shift;
            if byte < 0x80 {
                return n;
            }
            shift += 7;
        }
    }
    fn bytes(&mut self) -> &'a [u8] {
        let n = self.length();
        self.take(n)
    }
    fn text(&mut self) -> &'a str {
        core::str::from_utf8(self.bytes()).expect("checked by the engine")
    }
    fn ids(&mut self) -> &'a [Id] {
        let n = self.length();
        self.take(32 * n).as_chunks().0
    }
    fn maybe(&mut self) -> Option<u64> {
        (self.byte() == 1).then(|| self.u64())
    }
    fn object(&mut self) -> ObjectRef<'a> {
        let (id, version) = (self.array(), self.u64());
        self.take(1); // the length of a digest, always 32
        ObjectRef {
            id,
            version,
            digest: self.array(),
        }
    }
    fn argument(&mut self) -> Argument {
        match self.byte() {
            0 => Argument::Gas,
            1 => Argument::Input(self.u16()),
            2 => Argument::Result(self.u16()),
            _ => Argument::Nested(self.u16(), self.u16()),
        }
    }
    fn arguments(&mut self) -> Arguments<'a> {
        let left = self.length();
        Arguments { c: *self, left }
    }
    fn blobs(&mut self) -> Blobs<'a> {
        let left = self.length();
        Blobs { c: *self, left }
    }
}

/// A transaction whose bytes are valid.
#[derive(Clone, Copy)]
pub struct Transaction<'a> {
    b: &'a [u8],
    tape: &'a [u32],
}

impl<'a> Transaction<'a> {
    pub fn bytes(&self) -> &'a [u8] {
        self.b
    }

    // Byte 0 is the version, and byte 1 the kind. The first slot says where the kind ends.
    fn after_kind(&self) -> Cursor<'a> {
        Cursor {
            b: self.b,
            at: self.tape[0] as usize,
        }
    }

    pub fn kind(&self) -> Kind<'a> {
        let body = Programmable {
            b: self.b,
            tape: self.tape,
        };
        match self.b[1] {
            0 => Kind::Programmable(body),
            10 => Kind::ProgrammableSystem(body),
            tag => Kind::System {
                tag,
                bytes: &self.b[2..self.tape[0] as usize],
            },
        }
    }

    pub fn sender(&self) -> &'a Id {
        self.after_kind().array()
    }

    pub fn gas(&self) -> Gas<'a> {
        let mut c = self.after_kind();
        c.take(32);
        let left = c.length();
        let payment = Objects { c, left };
        c.take(73 * left);
        Gas {
            payment,
            owner: c.array(),
            price: c.u64(),
            budget: c.u64(),
        }
    }

    pub fn expiration(&self) -> Expiration<'a> {
        let mut c = self.after_kind();
        c.take(32);
        let coins = c.length();
        c.take(73 * coins + 48);
        match c.byte() {
            0 => Expiration::None,
            1 => Expiration::Epoch(c.u64()),
            tag => {
                let (min_epoch, max_epoch, min_timestamp, max_timestamp) =
                    (c.maybe(), c.maybe(), c.maybe(), c.maybe());
                c.take(1);
                let (chain, nonce) = (c.array(), c.u32());
                let proposers = (tag == 3 && c.byte() == 1).then(|| {
                    let (epoch, n) = (c.u64(), c.length());
                    Proposers {
                        epoch,
                        indices: c.take(4 * n).as_chunks().0,
                    }
                });
                Expiration::Valid(Validity {
                    min_epoch,
                    max_epoch,
                    min_timestamp,
                    max_timestamp,
                    chain,
                    nonce,
                    newer: tag == 3,
                    proposers,
                })
            }
        }
    }

    /// The transaction's ID on chain.
    pub fn digest(&self) -> Id {
        hash(b"TransactionData::", self.b)
    }
    /// What a wallet signs.
    pub fn signing_digest(&self) -> Id {
        hash(&[0, 0, 0], self.b)
    }
}

fn hash(prefix: &[u8], b: &[u8]) -> Id {
    Blake2b::<U32>::new()
        .chain_update(prefix)
        .chain_update(b)
        .finalize()
        .into()
}

#[derive(Clone, Copy)]
pub enum Kind<'a> {
    Programmable(Programmable<'a>),
    ProgrammableSystem(Programmable<'a>),
    /// Made by validators, never by a wallet: the variant's tag, and its bytes as they are.
    System {
        tag: u8,
        bytes: &'a [u8],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectRef<'a> {
    pub id: &'a Id,
    pub version: u64,
    pub digest: &'a Id,
}

#[derive(Clone, Copy)]
pub struct Gas<'a> {
    pub payment: Objects<'a>,
    /// Who pays: the sender or a sponsor.
    pub owner: &'a Id,
    pub price: u64,
    pub budget: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expiration<'a> {
    None,
    Epoch(u64),
    Valid(Validity<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Validity<'a> {
    pub min_epoch: Option<u64>,
    pub max_epoch: Option<u64>,
    pub min_timestamp: Option<u64>,
    pub max_timestamp: Option<u64>,
    pub chain: &'a Id,
    pub nonce: u32,
    /// Encoded as `Validity`, which can name proposers, and not as the older `ValidDuring`.
    pub newer: bool,
    pub proposers: Option<Proposers<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proposers<'a> {
    pub epoch: u64,
    indices: &'a [[u8; 4]],
}

impl<'a> Proposers<'a> {
    pub fn indices(&self) -> impl ExactSizeIterator<Item = u32> + 'a {
        self.indices.iter().map(|b| u32::from_le_bytes(*b))
    }
}

/// The inputs and commands that a user's transaction is made of. Any of them is found without reading the others.
#[derive(Clone, Copy)]
pub struct Programmable<'a> {
    b: &'a [u8],
    tape: &'a [u32],
}

impl<'a> Programmable<'a> {
    pub fn input_count(&self) -> usize {
        Cursor { b: self.b, at: 2 }.length()
    }
    pub fn command_count(&self) -> usize {
        Cursor {
            b: self.b,
            at: self.tape[2] as usize,
        }
        .length()
    }

    // Lists keep two words per item, the last item first: where it starts, and where its own slots are.
    fn item(&self, base: usize, n: usize, i: usize) -> Option<(Cursor<'a>, usize)> {
        let slot = base + 2 * n.checked_sub(i + 1)?;
        Some((
            Cursor {
                b: self.b,
                at: self.tape[slot] as usize,
            },
            self.tape[slot + 1] as usize,
        ))
    }

    pub fn input(&self, i: usize) -> Option<Input<'a>> {
        let (mut c, own) = self.item(4, self.input_count(), i)?;
        Some(match (c.byte(), c) {
            (0, mut c) => Input::Pure(c.bytes()),
            (1, mut c) => match c.byte() {
                0 => Input::Owned(c.object()),
                1 => Input::Shared {
                    id: c.array(),
                    version: c.u64(),
                    access: match c.byte() {
                        0 => Access::Immutable,
                        1 => Access::Mutable,
                        _ => Access::NonExclusiveWrite,
                    },
                },
                _ => Input::Receiving(c.object()),
            },
            (_, mut c) => {
                c.take(1); // the only kind of reservation: an amount
                let amount = c.u64();
                let coin = Type {
                    b: self.b,
                    tape: self.tape,
                    at: c.at + 1,
                    own: own + 2,
                };
                let mut c = Cursor {
                    b: self.b,
                    at: self.tape[own] as usize,
                };
                Input::Withdrawal {
                    amount,
                    coin,
                    from: match c.byte() {
                        0 => Source::Sender,
                        1 => Source::Sponsor,
                        2 => Source::Allowance {
                            funder: c.array(),
                            allowance: c.array(),
                        },
                        _ => Source::Frozen {
                            seized_from: c.array(),
                            seize_auth: c.array(),
                        },
                    },
                }
            }
        })
    }

    pub fn command(&self, i: usize) -> Option<Command<'a>> {
        let (mut c, own) = self.item(self.tape[3] as usize, self.command_count(), i)?;
        // Where a list in the middle of the command ends. Splits and merges have none.
        let after = || Cursor {
            b: self.b,
            at: self.tape[own] as usize,
        };
        Some(match c.byte() {
            0 => {
                let (package, module, function) = (c.array(), c.text(), c.text());
                let types = Types {
                    b: self.b,
                    tape: self.tape,
                    slots: own + 2,
                    n: c.length(),
                    next: 0,
                };
                Command::Call {
                    package,
                    module,
                    function,
                    types,
                    arguments: after().arguments(),
                }
            }
            1 => Command::Transfer {
                objects: c.arguments(),
                to: after().argument(),
            },
            2 => Command::Split {
                coin: c.argument(),
                amounts: c.arguments(),
            },
            3 => Command::Merge {
                into: c.argument(),
                coins: c.arguments(),
            },
            4 => Command::Publish {
                modules: c.blobs(),
                dependencies: after().ids(),
            },
            5 => {
                let of = (c.byte() == 1).then_some(Type {
                    b: self.b,
                    tape: self.tape,
                    at: c.at,
                    own: own + 2,
                });
                Command::MakeVector {
                    of,
                    items: after().arguments(),
                }
            }
            _ => {
                let (modules, mut c) = (c.blobs(), after());
                Command::Upgrade {
                    modules,
                    dependencies: c.ids(),
                    package: c.array(),
                    ticket: c.argument(),
                }
            }
        })
    }

    pub fn inputs(self) -> impl ExactSizeIterator<Item = Input<'a>> {
        (0..self.input_count()).map(move |i| self.input(i).expect("in range"))
    }
    pub fn commands(self) -> impl ExactSizeIterator<Item = Command<'a>> {
        (0..self.command_count()).map(move |i| self.command(i).expect("in range"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Immutable,
    Mutable,
    NonExclusiveWrite,
}

#[derive(Clone, Copy)]
pub enum Input<'a> {
    Pure(&'a [u8]),
    /// Owned by an address, or immutable.
    Owned(ObjectRef<'a>),
    Shared {
        id: &'a Id,
        version: u64,
        access: Access,
    },
    Receiving(ObjectRef<'a>),
    Withdrawal {
        amount: u64,
        coin: Type<'a>,
        from: Source<'a>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source<'a> {
    Sender,
    Sponsor,
    Allowance {
        funder: &'a Id,
        allowance: &'a Id,
    },
    Frozen {
        seized_from: &'a Id,
        seize_auth: &'a Id,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Argument {
    Gas,
    Input(u16),
    Result(u16),
    Nested(u16, u16),
}

#[derive(Clone, Copy)]
pub enum Command<'a> {
    Call {
        package: &'a Id,
        module: &'a str,
        function: &'a str,
        types: Types<'a>,
        arguments: Arguments<'a>,
    },
    Transfer {
        objects: Arguments<'a>,
        to: Argument,
    },
    Split {
        coin: Argument,
        amounts: Arguments<'a>,
    },
    Merge {
        into: Argument,
        coins: Arguments<'a>,
    },
    Publish {
        modules: Blobs<'a>,
        dependencies: &'a [Id],
    },
    MakeVector {
        of: Option<Type<'a>>,
        items: Arguments<'a>,
    },
    Upgrade {
        modules: Blobs<'a>,
        dependencies: &'a [Id],
        package: &'a Id,
        ticket: Argument,
    },
}

macro_rules! list {
    ($(#[$doc:meta])* $name:ident, $item:ty, $read:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy)]
        pub struct $name<'a> { c: Cursor<'a>, left: usize }
        impl<'a> Iterator for $name<'a> {
            type Item = $item;
            fn next(&mut self) -> Option<$item> {
                self.left = self.left.checked_sub(1)?;
                Some(self.c.$read())
            }
            fn size_hint(&self) -> (usize, Option<usize>) { (self.left, Some(self.left)) }
        }
        impl ExactSizeIterator for $name<'_> {}
    };
}
list!(/// The coins that pay for gas.
    Objects, ObjectRef<'a>, object);
list!(Arguments, Argument, argument);
list!(/// The compiled modules of a package.
    Blobs, &'a [u8], bytes);

#[derive(Clone, Copy)]
pub struct Types<'a> {
    b: &'a [u8],
    tape: &'a [u32],
    slots: usize,
    n: usize,
    next: usize,
}

impl<'a> Iterator for Types<'a> {
    type Item = Type<'a>;
    fn next(&mut self) -> Option<Type<'a>> {
        let slot = self.slots + 2 * self.n.checked_sub(self.next + 1)?;
        self.next += 1;
        Some(Type {
            b: self.b,
            tape: self.tape,
            at: self.tape[slot] as usize,
            own: self.tape[slot + 1] as usize,
        })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.n - self.next, Some(self.n - self.next))
    }
}
impl ExactSizeIterator for Types<'_> {}

/// A Move type.
#[derive(Clone, Copy)]
pub struct Type<'a> {
    b: &'a [u8],
    tape: &'a [u32],
    at: usize,
    own: usize,
}

#[derive(Clone, Copy)]
pub enum Shape<'a> {
    Bool,
    U8,
    U16,
    U32,
    U64,
    U128,
    U256,
    Address,
    Signer,
    Vector(Type<'a>),
    Struct {
        address: &'a Id,
        module: &'a str,
        name: &'a str,
        types: Types<'a>,
    },
}

impl<'a> Type<'a> {
    pub fn shape(&self) -> Shape<'a> {
        let mut c = Cursor {
            b: self.b,
            at: self.at,
        };
        match c.byte() {
            0 => Shape::Bool,
            1 => Shape::U8,
            2 => Shape::U64,
            3 => Shape::U128,
            4 => Shape::Address,
            5 => Shape::Signer,
            6 => Shape::Vector(Type {
                at: self.at + 1,
                ..*self
            }),
            7 => Shape::Struct {
                address: c.array(),
                module: c.text(),
                name: c.text(),
                types: Types {
                    b: self.b,
                    tape: self.tape,
                    slots: self.own,
                    n: c.length(),
                    next: 0,
                },
            },
            8 => Shape::U16,
            9 => Shape::U32,
            _ => Shape::U256,
        }
    }
}

/// `0x` and 64 digits.
#[derive(Clone, Copy)]
pub struct Hex<'a>(pub &'a [u8]);
impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("0x")?;
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// A name to show a person. The format allows any text here, so what isn't a Move name comes quoted and escaped, and
/// can't pass for something else on the screen.
#[derive(Clone, Copy)]
pub struct Name<'a>(pub &'a str);
impl fmt::Display for Name<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let plain = !self.0.is_empty()
            && !self.0.as_bytes()[0].is_ascii_digit()
            && self
                .0
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if plain {
            f.write_str(self.0)
        } else {
            write!(f, "\"{}\"", self.0.escape_default())
        }
    }
}

/// As Move writes it, such as `vector<0x…2::coin::Coin<0x…2::sui::SUI>>`.
impl fmt::Display for Type<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        // Types nest up to the engine's limit, so this goes forward through the bytes and doesn't call itself.
        let mut open = [0usize; bcs_core::MAX_DEPTH as usize + 1];
        let (mut deep, mut c) = (
            0,
            Cursor {
                b: self.b,
                at: self.at,
            },
        );
        loop {
            let inside = match c.byte() {
                6 => {
                    f.write_str("vector")?;
                    1
                }
                7 => {
                    write!(
                        f,
                        "{}::{}::{}",
                        Hex(c.array::<32>()),
                        Name(c.text()),
                        Name(c.text())
                    )?;
                    c.length()
                }
                tag => {
                    f.write_str(
                        [
                            "bool", "u8", "u64", "u128", "address", "signer", "", "", "u16", "u32",
                            "u256",
                        ][tag as usize],
                    )?;
                    0
                }
            };
            if inside > 0 {
                f.write_str("<")?;
                open[deep] = inside;
                deep += 1;
                continue;
            }
            // A type has ended, and maybe the ones around it.
            loop {
                if deep == 0 {
                    return Ok(());
                }
                open[deep - 1] -= 1;
                if open[deep - 1] > 0 {
                    f.write_str(", ")?;
                    break;
                }
                f.write_str(">")?;
                deep -= 1;
            }
        }
    }
}
