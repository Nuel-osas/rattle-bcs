//! One pass over the input: check every byte rule of BCS, and note an offset only where it can't be
//! recomputed in constant time. No recursion, no allocation, no `unsafe`.
//!
//! The caller owns all memory: the input, the frame stack and the tape.
#![no_std]
#![forbid(unsafe_code)]

/// Same limits as the reference `bcs` crate.
pub const MAX_LEN: u32 = (1 << 31) - 1;
pub const MAX_DEPTH: u32 = 500;
/// Vectors whose elements are cheap to skip get one offset per `STRIDE` elements.
pub const STRIDE: u32 = 16;

pub mod op {
    //! A schema is a flat list of words. The low byte is the opcode and the rest its argument.
    pub const RET: u32 = 0;
    /// `n` bytes with one room check, then `checks` words of `offset << 16 | kind << 8 | value`.
    pub const RUN: u32 = 1;
    /// `[BLOB | n, depth]`: length, then that many elements of `n` unconstrained bytes. Constant time.
    /// The depth is that of the containers in an element, and an empty list enters none.
    pub const BLOB: u32 = 2;
    pub const STR: u32 = 3;
    /// `[VRUN | n | checks, depth, check * checks]`: length, then that many RUNs.
    pub const VRUN: u32 = 4;
    /// `[VEC | kind, body, min_size, depth]`, where the kind is LIGHT, HEAVY or MAP.
    pub const VEC: u32 = 5;
    /// `[OPT, body, depth]`
    pub const OPT: u32 = 6;
    /// `[ENUM | n, depth, body * n]`
    pub const ENUM: u32 = 7;
    /// `[CALL, body, depth]`
    pub const CALL: u32 = 8;
    /// Note where the previous item ended.
    pub const MARK: u32 = 9;
    /// The end of a map's key: it must be greater than the previous key, as bytes.
    pub const KEY: u32 = 10;
    pub const LIGHT: u32 = 0;
    pub const HEAVY: u32 = 1;
    pub const MAP: u32 = 2;
    pub const IS_BOOL: u32 = 0;
    pub const IS_BYTE: u32 = 1;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Eof,
    /// Bytes are left after the value.
    Remaining,
    Bool,
    Option,
    Utf8,
    /// A length or tag that isn't in its shortest form, or doesn't fit in a `u32`.
    Uleb,
    Length,
    Variant,
    /// A byte that the schema fixes, such as the length of a digest.
    Constant,
    /// Keys out of order, or the same key twice.
    Map,
    Depth,
    /// The caller's tape or stack is too small. The input may still be valid.
    Tape,
    Stack,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str(match self {
            Error::Eof => "the input ends too early",
            Error::Remaining => "bytes are left over after the value",
            Error::Bool => "a bool is neither 0 nor 1",
            Error::Option => "an option is neither 0 nor 1",
            Error::Utf8 => "a text isn't valid UTF-8",
            Error::Uleb => "a length or tag isn't in its shortest form, or is over 32 bits",
            Error::Length => "a length is over the limit",
            Error::Variant => "an unknown variant",
            Error::Constant => "a fixed byte is wrong, such as the length of a digest",
            Error::Map => "a map's keys are out of order, or one is there twice",
            Error::Depth => "the value is nested too deep",
            Error::Tape => "the caller's tape is too small",
            Error::Stack => "the caller's stack is too small",
        })
    }
}
impl core::error::Error for Error {}

/// 16 bytes: four to a cache line.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Frame {
    op_pc: u16,
    depth: u16,
    left: u32,
    marks: u32,
    slots: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Used {
    pub tape: usize,
    pub frames: usize,
    /// Turns of the loop. The model in `spec/src/Engine.antt` takes the same number.
    pub steps: usize,
    /// Elements visited by VRUN, which takes them all in one turn.
    pub runs: usize,
}

#[inline(always)]
fn uleb(b: &[u8], pos: usize) -> Result<(u32, usize), Error> {
    let Some(&first) = b.get(pos) else {
        return Err(Error::Eof);
    };
    if first < 0x80 {
        return Ok((first as u32, pos + 1));
    }
    let mut value = (first & 0x7f) as u64;
    let mut at = pos + 1;
    let mut shift = 7;
    while shift < 35 {
        let Some(&byte) = b.get(at) else {
            return Err(Error::Eof);
        };
        at += 1;
        value |= ((byte & 0x7f) as u64) << shift;
        if byte < 0x80 {
            return if byte == 0 || value > u32::MAX as u64 {
                Err(Error::Uleb)
            } else {
                Ok((value as u32, at))
            };
        }
        shift += 7;
    }
    Err(Error::Uleb)
}

#[inline(always)]
fn length(b: &[u8], pos: usize) -> Result<(u32, usize), Error> {
    let (n, at) = uleb(b, pos)?;
    if n > MAX_LEN {
        Err(Error::Length)
    } else {
        Ok((n, at))
    }
}

/// The checks of a RUN whose bytes are `run`.
#[inline(always)]
fn constants(run: &[u8], checks: &[u32]) -> Result<(), Error> {
    for &c in checks {
        let byte = run[(c >> 16) as usize] as u32;
        if (c >> 8) & 0xff == op::IS_BOOL {
            if byte > 1 {
                return Err(Error::Bool);
            }
        } else if byte != c & 0xff {
            return Err(Error::Constant);
        }
    }
    Ok(())
}

/// Accepts `b` exactly when it is the encoding of a value of the schema's type.
///
/// The schema has to be a table that `bcs-schema` wrote, or one that the checker in `spec/src/Fits.antt` accepts. It
/// is trusted: any other words may panic, or give a wrong answer. The input isn't trusted, and may be anything.
pub fn validate(
    schema: &[u32],
    root: u32,
    b: &[u8],
    stack: &mut [Frame],
    tape: &mut [u32],
) -> Result<Used, Error> {
    let mut pos = 0usize;
    let mut sp = 0usize;
    let mut top = 0usize; // words of tape in use
    let mut used = Used::default();
    let mut pc;
    let mut depth;
    let mut marks;

    macro_rules! enter {
        ($body:expr, $depth:expr) => {{
            let body = $body as usize;
            let head = schema[body];
            depth = $depth;
            if depth + (head >> 16) > MAX_DEPTH {
                return Err(Error::Depth);
            }
            marks = top as u32;
            top += 2 * (head & 0xffff) as usize;
            if top > tape.len() {
                return Err(Error::Tape);
            }
            pc = body + 1;
        }};
    }
    macro_rules! push {
        ($op_pc:expr, $left:expr, $slots:expr) => {{
            if sp == stack.len() {
                return Err(Error::Stack);
            }
            stack[sp] = Frame {
                op_pc: $op_pc as u16,
                depth: depth as u16,
                left: $left,
                marks,
                slots: $slots,
            };
            sp += 1;
            if sp > used.frames {
                used.frames = sp
            }
        }};
    }

    if b.len() > u32::MAX as usize {
        return Err(Error::Length);
    } // offsets are 32 bits
    enter!(root, 0);
    loop {
        used.steps += 1;
        let word = schema[pc];
        let arg = word >> 8;
        match word & 0xff {
            op::RUN => {
                let (n, checks) = ((arg & 0xffff) as usize, (arg >> 16) as usize);
                if b.len() - pos < n {
                    return Err(Error::Eof);
                }
                constants(&b[pos..pos + n], &schema[pc + 1..pc + 1 + checks])?;
                pos += n;
                pc += 1 + checks;
            }
            op::BLOB => {
                let (n, at) = length(b, pos)?;
                if n > 0 && depth + schema[pc + 1] > MAX_DEPTH {
                    return Err(Error::Depth);
                }
                let bytes = n as u64 * arg as u64;
                if ((b.len() - at) as u64) < bytes {
                    return Err(Error::Eof);
                }
                pos = at + bytes as usize;
                pc += 2;
            }
            op::STR => {
                let (n, at) = length(b, pos)?;
                if b.len() - at < n as usize {
                    return Err(Error::Eof);
                }
                pos = at + n as usize;
                if core::str::from_utf8(&b[at..pos]).is_err() {
                    return Err(Error::Utf8);
                }
                pc += 1;
            }
            op::VRUN => {
                let (size, checks) = ((arg & 0xffff) as usize, (arg >> 16) as usize);
                let (n, at) = length(b, pos)?;
                if n > 0 && depth + schema[pc + 1] > MAX_DEPTH {
                    return Err(Error::Depth);
                }
                if ((b.len() - at) as u64) < n as u64 * size as u64 {
                    return Err(Error::Eof);
                }
                pos = at;
                for _ in 0..n {
                    constants(&b[pos..pos + size], &schema[pc + 2..pc + 2 + checks])?;
                    pos += size;
                }
                used.runs += n as usize;
                pc += 2 + checks;
            }
            op::VEC => {
                let (n, at) = length(b, pos)?;
                // Every element takes at least `min` bytes, so a forged length dies here, before any work.
                if ((b.len() - at) as u64) < n as u64 * schema[pc + 2] as u64 {
                    return Err(Error::Eof);
                }
                pos = at;
                let slots = top as u32;
                top += match arg {
                    op::HEAVY => 2 * n as usize,
                    op::MAP => 3, // where the previous key starts and ends, and where this one starts
                    _ => (n.saturating_sub(1) / STRIDE) as usize,
                };
                if top > tape.len() {
                    return Err(Error::Tape);
                }
                if arg == op::MAP {
                    tape[slots as usize] = u32::MAX
                }
                push!(pc, n, slots);
                pc = usize::MAX; // go to the loop's head below
            }
            op::OPT => {
                let Some(&tag) = b.get(pos) else {
                    return Err(Error::Eof);
                };
                pos += 1;
                match tag {
                    0 => pc += 3,
                    1 => {
                        if schema[pc + 3] != op::RET {
                            push!(pc, 0, 0)
                        }
                        enter!(schema[pc + 1], depth + schema[pc + 2]);
                    }
                    _ => return Err(Error::Option),
                }
            }
            op::ENUM => {
                let (tag, at) = uleb(b, pos)?;
                if tag >= arg {
                    return Err(Error::Variant);
                }
                pos = at;
                // In tail position nothing is left to come back to, so there is no frame.
                if schema[pc + 2 + arg as usize] != op::RET {
                    push!(pc, 0, 0)
                }
                enter!(schema[pc + 2 + tag as usize], depth + schema[pc + 1]);
            }
            op::CALL => {
                if schema[pc + 3] != op::RET {
                    push!(pc, 0, 0)
                }
                enter!(schema[pc + 1], depth + schema[pc + 2]);
            }
            op::MARK => {
                let at = (marks + 2 * arg) as usize;
                tape[at] = pos as u32;
                tape[at + 1] = top as u32;
                pc += 1;
            }
            op::KEY => {
                // Whatever the key pushed has been popped, so the innermost frame is the map's.
                let s = stack[sp - 1].slots as usize;
                let start = tape[s + 2] as usize;
                if tape[s] != u32::MAX && b[tape[s] as usize..tape[s + 1] as usize] >= b[start..pos]
                {
                    return Err(Error::Map);
                }
                tape[s] = start as u32;
                tape[s + 1] = pos as u32;
                pc += 1;
            }
            _ => pc = usize::MAX, // RET
        }
        if pc != usize::MAX {
            continue;
        }
        // Return to the innermost frame: start its next element, or carry on after it.
        if sp == 0 {
            used.tape = top;
            return if pos == b.len() {
                Ok(used)
            } else {
                Err(Error::Remaining)
            };
        }
        let f = &mut stack[sp - 1];
        let at = f.op_pc as usize;
        if f.left > 0 {
            f.left -= 1;
            if schema[at] >> 8 == op::MAP {
                tape[f.slots as usize + 2] = pos as u32;
            } else if schema[at] >> 8 == op::HEAVY {
                let slot = (f.slots + 2 * f.left) as usize;
                tape[slot] = pos as u32;
                tape[slot + 1] = top as u32;
            } else if (f.left + 1).is_multiple_of(STRIDE) {
                let slot = f.slots + (f.left + 1) / STRIDE - 1;
                // The first element's offset is already known, so it may have no slot.
                if slot < top as u32 && (slot as usize) < tape.len() {
                    tape[slot as usize] = pos as u32
                }
            }
            let d = f.depth as u32 + schema[at + 3];
            enter!(schema[at + 1], d);
        } else {
            sp -= 1;
            depth = f.depth as u32;
            marks = f.marks;
            pc = at
                + match schema[at] & 0xff {
                    op::VEC => 4,
                    op::ENUM => 2 + (schema[at] >> 8) as usize,
                    _ => 3,
                };
        }
    }
}
