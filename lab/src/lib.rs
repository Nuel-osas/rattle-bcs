//! What the experiments share: the real transactions, and how they are damaged.
use base64::Engine;
use bcs_schema::Exact;
use std::collections::BTreeMap;

pub const DIGESTS: &[Exact] = &[Exact {
    name: "Digest",
    bytes: 32,
}];

/// Real mainnet transactions: the digest that the chain gives each, and its bytes.
pub fn transactions() -> Vec<(String, Vec<u8>)> {
    let txs: BTreeMap<String, String> =
        serde_json::from_str(include_str!("../data/txs.json")).unwrap();
    txs.into_iter()
        .map(|(d, b)| {
            (
                d,
                base64::engine::general_purpose::STANDARD.decode(b).unwrap(),
            )
        })
        .collect()
}

pub struct Rng(pub u64);
impl Rng {
    pub fn number(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.number() % n.max(1) as u64) as usize
    }
}

/// One to three small wounds, mostly where the structure is.
pub fn damage(r: &mut Rng, src: &[u8], other: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(src);
    for _ in 0..1 + r.below(3) {
        let i = r.below(out.len());
        match r.below(8) {
            0 => out[i] ^= 1 << r.below(8),
            1 => out[i] = r.number() as u8,
            2 => out.truncate(i),
            3 => out.insert(i, r.number() as u8),
            4 => {
                if !out.is_empty() {
                    out.remove(i);
                }
            }
            // Small tags and lengths are where the structure is.
            5 => out[i] = r.below(12) as u8,
            // The same number in a longer form, which canonical encoding forbids.
            6 => {
                if out[i] < 0x80 {
                    out[i] |= 0x80;
                    out.insert(i + 1, 0)
                }
            }
            _ => {
                let j = r.below(other.len());
                let n = r.below(40).min(other.len() - j);
                out.splice(i..i, other[j..j + n].iter().copied());
            }
        }
        if out.is_empty() {
            return;
        }
    }
}
