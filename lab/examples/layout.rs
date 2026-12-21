//! Prints where everything in one real transaction lies, and the tape that the core wrote for it.
use base64::Engine;
use bcs_core::{validate, Frame};
use sui_sdk_types::{Command, Input, Transaction, TransactionKind};

fn main() {
    let here = concat!(env!("CARGO_MANIFEST_DIR"), "/data/");
    let reg =
        bcs_schema::registry(&std::fs::read_to_string(format!("{here}sui-format.yaml")).unwrap())
            .unwrap();
    let schema = bcs_schema::compile(
        &reg,
        "TransactionData",
        &[bcs_schema::Exact {
            name: "Digest",
            bytes: 32,
        }],
    )
    .unwrap();
    let txs: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(format!("{here}txs.json")).unwrap()).unwrap();
    let want = std::env::args().nth(1);
    for (digest, b) in txs {
        let b = base64::engine::general_purpose::STANDARD.decode(b).unwrap();
        let t: Transaction = bcs::from_bytes(&b).unwrap();
        let TransactionKind::ProgrammableTransaction(p) = &t.kind else {
            continue;
        };
        if want.is_none() {
            if (3..6).contains(&p.inputs.len())
                && (2..5).contains(&p.commands.len())
                && b.len() < 700
            {
                println!(
                    "{digest} {} inputs {} commands {} bytes",
                    p.inputs.len(),
                    p.commands.len(),
                    b.len()
                )
            }
            continue;
        }
        if want.as_deref() != Some(&digest) {
            continue;
        }
        let mut tape = vec![0; 4096];
        let u = validate(&schema, 0, &b, &mut [Frame::default(); 64], &mut tape).unwrap();
        println!(
            "{digest} {} bytes; tape {:?}; {u:?}",
            b.len(),
            &tape[..u.tape]
        );
        for (i, x) in p.inputs.iter().enumerate() {
            let s = tape[4 + 2 * (p.inputs.len() - 1 - i)] as usize;
            println!(
                "input {i} {s}..{} {}",
                s + bcs::to_bytes(x).unwrap().len(),
                match x {
                    Input::Pure(v) => format!("pure {} bytes", v.len()),
                    Input::Shared(_) => "shared object".into(),
                    Input::ImmutableOrOwned(_) => "owned object".into(),
                    _ => "other".into(),
                }
            );
        }
        for (i, x) in p.commands.iter().enumerate() {
            let s = tape[tape[3] as usize + 2 * (p.commands.len() - 1 - i)] as usize;
            println!(
                "command {i} {s}..{} {}",
                s + bcs::to_bytes(x).unwrap().len(),
                match x {
                    Command::MoveCall(m) => format!(
                        "{}::{} types {} args {}",
                        m.module,
                        m.function,
                        m.type_arguments.len(),
                        m.arguments.len()
                    ),
                    other => format!("{other:?}").chars().take(30).collect(),
                }
            );
        }
        println!(
            "sender {}; gas objects {}; expiration {} bytes",
            tape[0],
            t.gas_payment.objects.len(),
            bcs::to_bytes(&t.expiration).unwrap().len()
        );
    }
}
