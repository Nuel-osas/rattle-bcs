//! Edges that random damage rarely reaches, each checked against the official `bcs` crate.
use bcs_core::{validate, Error, Frame, Used, MAX_LEN};
use serde_reflection::{
    json_converter::{DeserializationContext, EmptyEnvironment},
    Format, Registry,
};

const TYPES: &str = "
Tree:
  ENUM:
    0:
      Leaf: UNIT
    1:
      Wrap:
        NEWTYPE:
          TYPENAME: Tree
    2:
      Many:
        NEWTYPE:
          SEQ:
            TYPENAME: Tree
Table:
  STRUCT:
    - entries:
        MAP:
          KEY: STR
          VALUE:
            SEQ:
              SEQ: U8
    - after: BOOL
Nested:
  STRUCT:
    - outer:
        MAP:
          KEY: U16
          VALUE:
            MAP:
              KEY: U8
              VALUE: U8
Pair:
  STRUCT:
    - a: BOOL
    - b: U8
Plain:
  NEWTYPESTRUCT: U16
Chain:
  ENUM:
    0:
      Pairs:
        NEWTYPE:
          SEQ:
            TYPENAME: Pair
    1:
      Next:
        NEWTYPE:
          TYPENAME: Chain
    2:
      Plains:
        NEWTYPE:
          SEQ:
            TYPENAME: Plain
Maybe:
  STRUCT:
    - a:
        OPTION: U8
    - b: BOOL
Inputs:
  STRUCT:
    - items:
        SEQ:
          SEQ: BOOL
";

fn run(root: &str, b: &[u8]) -> Result<Used, Error> {
    let reg = bcs_schema::registry(TYPES).unwrap();
    let schema = bcs_schema::compile(&reg, root, &[]).unwrap();
    let ours = validate(
        &schema,
        0,
        b,
        &mut [Frame::default(); 1100],
        &mut vec![0; 1 << 20],
    );
    let theirs = reference(&reg, root, b);
    assert_eq!(
        ours.is_ok(),
        theirs.is_ok(),
        "{root} {b:?}: {ours:?} {theirs:?}"
    );
    ours
}
fn reference(reg: &Registry, root: &str, b: &[u8]) -> Result<(), String> {
    let seed = DeserializationContext {
        format: Format::TypeName(root.into()),
        registry: reg,
        environment: &EmptyEnvironment,
    };
    bcs::from_bytes_seed(seed, b)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn nesting_stops_at_exactly_500() {
    let nest = |n: usize, by: &[u8]| {
        let mut v = by.repeat(n - 1);
        v.push(0);
        v
    };
    // Wrap is in tail position, so 500 levels need no stack at all.
    assert_eq!(run("Tree", &nest(500, &[1])).unwrap().frames, 0);
    assert_eq!(run("Tree", &nest(501, &[1])), Err(Error::Depth));
    assert_eq!(run("Tree", &nest(500, &[2, 1])).unwrap().frames, 499);
    assert_eq!(run("Tree", &nest(501, &[2, 1])), Err(Error::Depth));
}

#[test]
fn keys_must_rise() {
    let t = |keys: &[&str]| {
        let mut v = vec![keys.len() as u8];
        for k in keys {
            v.push(k.len() as u8);
            v.extend(k.bytes());
            v.extend([1, 2, 7, 7])
        }
        v.push(1);
        run("Table", &v).map(|_| ())
    };
    assert_eq!(t(&[]), Ok(()));
    assert_eq!(t(&["a", "b", "c"]), Ok(()));
    assert_eq!(t(&["a", "a"]), Err(Error::Map));
    assert_eq!(t(&["b", "a"]), Err(Error::Map));
    // The order is that of the encoded bytes, so a longer key comes after every shorter one.
    assert_eq!(t(&["b", "aa"]), Ok(()));
    assert_eq!(t(&["aa", "b"]), Err(Error::Map));
    // An inner map must not disturb the outer map's keys.
    assert!(run("Nested", &[2, 1, 0, 2, 5, 0, 6, 0, 2, 0, 1, 1, 0]).is_ok());
    assert_eq!(
        run("Nested", &[2, 2, 0, 2, 5, 0, 6, 0, 1, 0, 1, 1, 0]),
        Err(Error::Map)
    );
}

#[test]
fn numbers_have_one_form() {
    for bad in [
        &[0x80, 0x00][..],
        &[0x81, 0x80, 0x00],
        &[0xff, 0xff, 0xff, 0xff, 0x10],
        &[0x80, 0x80, 0x80, 0x80, 0x80, 0x01],
    ] {
        assert_eq!(run("Inputs", bad), Err(Error::Uleb), "{bad:?}");
    }
    assert_eq!(
        run("Inputs", &[0xff, 0xff, 0xff, 0xff, 0x0f]),
        Err(Error::Length)
    );
}

#[test]
fn a_forged_length_costs_nothing() {
    assert_eq!(MAX_LEN, 0x7fff_ffff);
    // It is refused before a single slot of tape is reserved, so it isn't Error::Tape.
    assert_eq!(
        run("Inputs", &[0xff, 0xff, 0xff, 0xff, 0x07]),
        Err(Error::Eof)
    );
    let empty = "E:\n  STRUCT:\n    - v:\n        SEQ: UNIT\n";
    assert!(bcs_schema::compile(&bcs_schema::registry(empty).unwrap(), "E", &[]).is_err());
}

#[test]
fn every_length_around_the_stride() {
    for n in 0..100usize {
        let mut v = vec![n as u8];
        for i in 0..n {
            v.push((i % 3) as u8);
            v.extend(std::iter::repeat_n(1, i % 3))
        }
        assert!(run("Inputs", &v).is_ok());
        for cut in 0..v.len() {
            assert!(run("Inputs", &v[..cut]).is_err())
        }
    }
}

#[test]
fn too_little_memory_is_an_error_and_never_a_wrong_answer() {
    let reg = bcs_schema::registry(TYPES).unwrap();
    let schema = bcs_schema::compile(&reg, "Tree", &[]).unwrap();
    let b = [2, 2, 2, 1, 0, 2, 0];
    let need = validate(&schema, 0, &b, &mut [Frame::default(); 8], &mut [0; 64]).unwrap();
    for frames in 0..=need.frames {
        for tape in 0..=need.tape {
            let got = validate(
                &schema,
                0,
                &b,
                &mut vec![Frame::default(); frames],
                &mut vec![0; tape],
            );
            if frames == need.frames && tape == need.tape {
                assert_eq!(got, Ok(need))
            } else {
                assert!(matches!(got, Err(Error::Tape | Error::Stack)))
            }
        }
    }
}

#[test]
fn small_sets_have_hard_ends() {
    // Found missing by breaking the core on purpose: see the README.
    assert!(run("Inputs", &[1, 2, 0, 1]).is_ok());
    for bad in 2..=255u8 {
        assert_eq!(run("Inputs", &[1, 1, bad]), Err(Error::Bool))
    }
    assert_eq!(run("Table", &[0, 2]), Err(Error::Bool));
    for tag in 3..128u8 {
        for rest in [&[][..], &[0], &[1, 0], &[0, 0]] {
            assert_eq!(run("Tree", &[&[tag], rest].concat()), Err(Error::Variant));
        }
    }
    assert!(run("Maybe", &[0, 1]).is_ok() && run("Maybe", &[1, 7, 1]).is_ok());
    for bad in 2..=255u8 {
        for rest in [&[1][..], &[7, 1]] {
            assert_eq!(run("Maybe", &[&[bad], rest].concat()), Err(Error::Option));
        }
    }
}

/// Only elements of no size can show where the official crate stops. The spec's `longest` and `too_long` say the same.
#[test]
fn lengths_stop_at_2_to_the_31() {
    assert_eq!(
        bcs::from_bytes::<Vec<()>>(&[0xff, 0xff, 0xff, 0xff, 0x07]).map(|v| v.len()),
        Ok(MAX_LEN as usize)
    );
    assert!(bcs::from_bytes::<Vec<()>>(&[0x80, 0x80, 0x80, 0x80, 0x08]).is_err());
}

/// An empty list enters no container, so it may stand where its elements no longer could.
#[test]
fn an_empty_list_costs_no_depth() {
    for last in [0, 2] {
        let chain = |n: usize, list: &[u8]| {
            let mut v = vec![1; n - 1];
            v.push(last);
            v.extend(list);
            run("Chain", &v).map(|_| ())
        };
        assert_eq!(chain(499, &[1, 1, 7]), Ok(()));
        assert_eq!(chain(500, &[1, 1, 7]), Err(Error::Depth));
        assert_eq!(chain(500, &[0]), Ok(()));
        assert_eq!(chain(501, &[0]), Err(Error::Depth));
    }
}
