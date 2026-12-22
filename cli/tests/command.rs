//! The command as a person runs it.
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

const EXAMPLE: &str = include_str!("../example.txt");
const SHOWN: &str = include_str!("example.out");

fn run(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sui-read"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

#[test]
fn shows_the_example() {
    let out = run(EXAMPLE);
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), SHOWN);
}

#[test]
fn reads_base64_that_was_broken_into_lines() {
    for end in ["\n", "\r\n"] {
        let lines: Vec<&str> = EXAMPLE
            .trim()
            .as_bytes()
            .chunks(76)
            .map(|l| std::str::from_utf8(l).unwrap())
            .collect();
        assert!(lines.len() > 1);
        assert_eq!(run(&lines.join(end)).stdout, SHOWN.as_bytes());
    }
}

/// `sui-read | head` closes the pipe before everything is written.
#[test]
#[cfg(unix)]
fn a_reader_that_stops_early_is_no_error() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_sui-read"))
        .arg(EXAMPLE.trim())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
}

#[test]
fn what_is_not_a_transaction_fails_and_says_why() {
    for (input, why) in [
        ("%", "not base64"),
        ("", "the input ends too early"),
        ("AAAA", "the input ends too early"),
        ("//////8=", "a length or tag isn't in its shortest form"),
    ] {
        let out = run(input);
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(said.contains(why), "{input}: {said}");
    }
}
