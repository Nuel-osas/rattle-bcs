//! `sui-read <transaction in base64>`, or the same on standard input: what the bytes say, before anyone signs them.
use base64::{engine::general_purpose::STANDARD, Engine};
use bcs_sui::{
    Argument, Arguments, Command, Error, Expiration, Frame, Hex, Input, Kind, Name, ObjectRef,
    Source, Transaction, Validity,
};
use std::{
    fmt::Write as _,
    io::{self, Read as _, Write as _},
    process::ExitCode,
};

fn main() -> ExitCode {
    let mut text = match std::env::args().nth(1) {
        Some(a) if a == "-h" || a == "--help" => {
            println!("sui-read <transaction in base64>, or the same on standard input");
            return ExitCode::SUCCESS;
        }
        Some(a) => a,
        None => {
            let mut s = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut s) {
                return fail(format!("can't read the input: {e}"));
            }
            s
        }
    };
    // `base64` breaks its lines on Linux, and so do mail and chat.
    text.retain(|c| !c.is_ascii_whitespace());
    let bytes = match STANDARD.decode(&text) {
        Ok(b) => b,
        Err(e) => return fail(format!("not base64: {e}")),
    };
    // Enough for any transaction seen on chain, and doubled for one that needs more.
    let (mut stack, mut words) = (vec![Frame::default(); 1024], 4096);
    loop {
        match bcs_sui::read(&bytes, &mut stack, &mut vec![0; words]) {
            Ok(tx) => {
                return match io::stdout().write_all(describe(&tx).as_bytes()) {
                    // A reader such as `head` may stop early.
                    Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
                        fail(format!("can't write the output: {e}"))
                    }
                    _ => ExitCode::SUCCESS,
                };
            }
            // A slot takes two words, and most need a byte of their own in the input.
            Err(Error::Tape) if words < 16 * bytes.len() => words *= 2,
            Err(e) => return fail(format!("not a Sui transaction: {}", reason(e))),
        }
    }
}

fn fail(why: String) -> ExitCode {
    eprintln!("{why}");
    ExitCode::FAILURE
}

fn reason(e: Error) -> &'static str {
    match e {
        Error::Eof => "it ends too early",
        Error::Remaining => "bytes are left over after it",
        Error::Bool => "a bool is neither 0 nor 1",
        Error::Option => "an option is neither 0 nor 1",
        Error::Utf8 => "a name isn't valid text",
        Error::Uleb => "a length or tag isn't in its shortest form",
        Error::Length => "a length is over the limit",
        Error::Variant => "an unknown variant",
        Error::Constant => "a digest isn't 32 bytes long",
        Error::Map => "a map's keys are out of order",
        Error::Depth => "it is nested too deep",
        Error::Tape | Error::Stack => "it needs more memory than this tool allows",
    }
}

fn digest(id: &[u8; 32]) -> String {
    bs58::encode(id).into_string()
}
fn sui(mist: u64) -> String {
    let s = format!("{}.{:09}", mist / 1_000_000_000, mist % 1_000_000_000);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}
fn object(o: &ObjectRef) -> String {
    format!(
        "{} version {} digest {}",
        Hex(o.id),
        o.version,
        digest(o.digest)
    )
}
fn argument(a: Argument) -> String {
    match a {
        Argument::Gas => "gas".into(),
        Argument::Input(i) => format!("input {i}"),
        Argument::Result(i) => format!("result {i}"),
        Argument::Nested(i, j) => format!("result {i}.{j}"),
    }
}
fn arguments(a: Arguments) -> String {
    a.map(argument).collect::<Vec<_>>().join(", ")
}

fn describe(tx: &Transaction) -> String {
    let mut s = String::new();
    write(tx, &mut s).expect("a String takes any text");
    s
}

fn write(tx: &Transaction, s: &mut String) -> std::fmt::Result {
    let gas = tx.gas();
    writeln!(s, "Transaction  {}", digest(&tx.digest()))?;
    writeln!(s, "To sign      {}", Hex(&tx.signing_digest()))?;
    writeln!(s, "Sender       {}", Hex(tx.sender()))?;
    writeln!(
        s,
        "Gas          up to {} SUI, at {} MIST per unit",
        sui(gas.budget),
        gas.price
    )?;
    writeln!(
        s,
        "Gas paid by  {}",
        if gas.owner == tx.sender() {
            "the sender".into()
        } else {
            format!("{} (a sponsor)", Hex(gas.owner))
        }
    )?;
    for coin in gas.payment {
        writeln!(s, "  coin {}", object(&coin))?
    }
    match tx.expiration() {
        Expiration::None => writeln!(s, "Expires      never")?,
        Expiration::Epoch(e) => writeln!(s, "Expires      after epoch {e}")?,
        Expiration::Valid(v) => validity(&v, s)?,
    }
    let body = match tx.kind() {
        Kind::Programmable(p) => p,
        Kind::ProgrammableSystem(p) => {
            writeln!(s, "\nA system transaction, made by validators.")?;
            p
        }
        Kind::System { tag, bytes } => {
            return writeln!(
                s,
                "\nA system transaction of kind {tag}, made by validators: {} bytes, not shown.",
                bytes.len()
            )
        }
    };
    writeln!(s, "\nInputs")?;
    for (i, input) in body.inputs().enumerate() {
        write!(s, "  {i}  ")?;
        match input {
            Input::Pure(b) => writeln!(s, "value {}", Hex(b))?,
            Input::Owned(o) => writeln!(s, "object {}", object(&o))?,
            Input::Shared {
                id,
                version,
                access,
            } => writeln!(
                s,
                "shared object {} since version {version}, {}",
                Hex(id),
                match access {
                    bcs_sui::Access::Immutable => "read only",
                    bcs_sui::Access::Mutable => "can change",
                    bcs_sui::Access::NonExclusiveWrite => "can change, together with others",
                }
            )?,
            Input::Receiving(o) => writeln!(s, "received object {}", object(&o))?,
            Input::Withdrawal { amount, coin, from } => writeln!(
                s,
                "withdraw up to {amount} base units of {coin} from {}",
                match from {
                    Source::Sender => "the sender's balance".into(),
                    Source::Sponsor => "the sponsor's balance".into(),
                    Source::Allowance { funder, allowance } =>
                        format!("{}, by allowance {}", Hex(funder), Hex(allowance)),
                    Source::Frozen {
                        seized_from,
                        seize_auth,
                    } => format!(
                        "the frozen address {}, by authority {}",
                        Hex(seized_from),
                        Hex(seize_auth)
                    ),
                }
            )?,
        }
    }
    writeln!(s, "\nCommands")?;
    for (i, command) in body.commands().enumerate() {
        write!(s, "  {i}  ")?;
        match command {
            Command::Call {
                package,
                module,
                function,
                types,
                arguments: a,
            } => {
                write!(
                    s,
                    "call {}::{}::{}",
                    Hex(package),
                    Name(module),
                    Name(function)
                )?;
                if types.len() > 0 {
                    write!(
                        s,
                        "<{}>",
                        types.map(|t| t.to_string()).collect::<Vec<_>>().join(", ")
                    )?
                }
                writeln!(s, "({})", arguments(a))?;
            }
            Command::Transfer { objects, to } => {
                writeln!(s, "send {} to {}", arguments(objects), argument(to))?
            }
            Command::Split { coin, amounts } => {
                writeln!(s, "split {} into {}", argument(coin), arguments(amounts))?
            }
            Command::Merge { into, coins } => {
                writeln!(s, "merge {} into {}", arguments(coins), argument(into))?
            }
            Command::Publish {
                modules,
                dependencies,
            } => writeln!(
                s,
                "publish a package of {} modules, with {} dependencies",
                modules.len(),
                dependencies.len()
            )?,
            Command::MakeVector { of, items } => writeln!(
                s,
                "make a vector{} of {}",
                of.map_or(String::new(), |t| format!("<{t}>")),
                arguments(items)
            )?,
            Command::Upgrade {
                modules,
                dependencies,
                package,
                ticket,
            } => writeln!(
                s,
                "upgrade {} to {} modules, with {} dependencies, by ticket {}",
                Hex(package),
                modules.len(),
                dependencies.len(),
                argument(ticket)
            )?,
        }
    }
    Ok(())
}

fn validity(v: &Validity, s: &mut String) -> std::fmt::Result {
    let range = |unit: &str, from: Option<u64>, to: Option<u64>| match (from, to) {
        (None, None) => None,
        (Some(a), Some(b)) => Some(format!("{unit} {a} to {b}")),
        (Some(a), None) => Some(format!("from {unit} {a} on")),
        (None, Some(b)) => Some(format!("up to {unit} {b}")),
    };
    let limits: Vec<String> = [
        range("epoch", v.min_epoch, v.max_epoch),
        range("timestamp", v.min_timestamp, v.max_timestamp),
    ]
    .into_iter()
    .flatten()
    .collect();
    writeln!(
        s,
        "Valid        {}, on chain {}, nonce {}",
        if limits.is_empty() {
            "always".into()
        } else {
            limits.join(" and ")
        },
        digest(v.chain),
        v.nonce
    )?;
    if let Some(p) = v.proposers {
        writeln!(
            s,
            "Proposed by  validators {:?} of epoch {}",
            p.indices().collect::<Vec<_>>(),
            p.epoch
        )?
    }
    Ok(())
}
