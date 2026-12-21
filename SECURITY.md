# Security

This is an experiment. Don't use it to protect anything yet, and don't rely on it in a wallet or a node.

## Reporting a flaw

Please report privately, not in a public issue, if you find:

- input that the decoder reads differently from Sui,
- a field that `bcs-sui` gives wrongly, or
- a gap in a proof that would let wrong input through.

On GitHub, open the **Security** tab of this repository and choose **Report a vulnerability**. Include the bytes in base64, what you expected, and what happened.

## Scope

| In scope | Report elsewhere |
|---|---|
| `bcs-core`, `bcs-schema`, `bcs-sui`, `sui-read` and the proofs in `spec/` | AnTT itself: [anthropics/rattle](https://github.com/anthropics/rattle) |
| | Sui itself: Mysten Labs |

`lab/` is test code and out of scope.

## Supported versions

Only the latest commit on `main`.
