//! Registry in, flat schema out. Anything this can't express exactly is an error, never a guess.
use bcs_core::op;
use serde_reflection::{ContainerFormat, Format, FormatHolder, Named, Registry, VariantFormat};
use std::collections::{BTreeMap, HashMap, HashSet};

pub type Result<T> = std::result::Result<T, String>;

/// A type whose Rust decoder is stricter than the registry says.
#[derive(Clone)]
pub struct Exact {
    pub name: &'static str,
    /// Encoded as a length-prefixed byte string that always has this length: 127 at most, so that the length is one
    /// byte. The registry has to call the type a byte string.
    pub bytes: u8,
}

pub fn registry(yaml: &str) -> Result<Registry> {
    // Insta snapshots put their own header between two `---` lines.
    let body = yaml
        .strip_prefix("---\n")
        .and_then(|r| r.split_once("\n---\n"))
        .map_or(yaml, |(_, b)| b);
    serde_yaml::from_str(body).map_err(|e| e.to_string())
}

#[derive(Clone, Debug)]
enum Kind {
    Run(usize, Vec<(usize, u32, u32)>),
    /// Size and depth of an element.
    Blob(usize, u32),
    Str,
    VRun(usize, Vec<(usize, u32, u32)>, u32),
    Vec(usize),
    Map(usize),
    Key,
    Opt(usize),
    Enum(Vec<usize>),
    Call(usize),
}

#[derive(Clone, Default, Debug)]
struct Block {
    items: Vec<(Kind, u32)>,
    /// Containers entered no matter what the input holds.
    depth: u32,
}

struct Compiler<'a> {
    reg: &'a Registry,
    exact: &'a [Exact],
    recursive: HashSet<String>,
    blocks: Vec<Block>,
    named: HashMap<String, usize>,
}

fn names(f: &ContainerFormat) -> Vec<String> {
    let mut out = vec![];
    let _ = f.visit(&mut |f| {
        if let Format::TypeName(n) = f {
            out.push(n.clone())
        }
        Ok(())
    });
    out
}

fn recursive(reg: &Registry) -> HashSet<String> {
    let edges: BTreeMap<&String, Vec<String>> = reg.iter().map(|(n, f)| (n, names(f))).collect();
    reg.keys()
        .filter(|start| {
            let (mut seen, mut todo) = (HashSet::new(), edges[start].clone());
            while let Some(n) = todo.pop() {
                if &n == *start {
                    return true;
                }
                if seen.insert(n.clone()) {
                    todo.extend(edges.get(&n).cloned().unwrap_or_default())
                }
            }
            false
        })
        .cloned()
        .collect()
}

impl Compiler<'_> {
    fn fixed(b: &mut Block, n: usize, checks: Vec<(usize, u32, u32)>) {
        if n == 0 {
            return;
        }
        if let Some((Kind::Run(len, old), _)) = b.items.last_mut() {
            old.extend(checks.into_iter().map(|(o, k, v)| (o + *len, k, v)));
            *len += n;
        } else {
            b.items.push((Kind::Run(n, checks), 0));
        }
    }

    fn block(&mut self, build: impl FnOnce(&mut Self, &mut Block) -> Result<()>) -> Result<usize> {
        let id = self.blocks.len();
        self.blocks.push(Block::default());
        let mut b = Block::default();
        build(self, &mut b)?;
        self.blocks[id] = b;
        Ok(id)
    }

    fn fields(&mut self, fs: &[Named<Format>], d: u32, b: &mut Block) -> Result<()> {
        fs.iter().try_for_each(|f| self.format(&f.value, d, b))
    }

    fn container(&mut self, f: &ContainerFormat, d: u32, b: &mut Block) -> Result<()> {
        let d = d + 1;
        b.depth = b.depth.max(d);
        match f {
            ContainerFormat::UnitStruct => Ok(()),
            ContainerFormat::NewTypeStruct(f) => self.format(f, d, b),
            ContainerFormat::TupleStruct(fs) => fs.iter().try_for_each(|f| self.format(f, d, b)),
            ContainerFormat::Struct(fs) => self.fields(fs, d, b),
            ContainerFormat::Enum(vs) => {
                if vs.keys().copied().ne(0..vs.len() as u32) {
                    return Err("enum tags have a gap".into());
                }
                let mut ids = vec![];
                for v in vs.values() {
                    ids.push(self.block(|c, b| match &v.value {
                        VariantFormat::Unit => Ok(()),
                        VariantFormat::NewType(f) => c.format(f, 0, b),
                        VariantFormat::Tuple(fs) => fs.iter().try_for_each(|f| c.format(f, 0, b)),
                        VariantFormat::Struct(fs) => c.fields(fs, 0, b),
                        VariantFormat::Variable(_) => Err("untraced variant".into()),
                    })?);
                }
                b.items.push((Kind::Enum(ids), d));
                Ok(())
            }
        }
    }

    fn format(&mut self, f: &Format, d: u32, b: &mut Block) -> Result<()> {
        use Format::*;
        match f {
            Unit => {}
            Bool => Self::fixed(b, 1, vec![(0, op::IS_BOOL, 0)]),
            I8 | U8 => Self::fixed(b, 1, vec![]),
            I16 | U16 => Self::fixed(b, 2, vec![]),
            I32 | U32 => Self::fixed(b, 4, vec![]),
            I64 | U64 => Self::fixed(b, 8, vec![]),
            I128 | U128 => Self::fixed(b, 16, vec![]),
            Bytes => b.items.push((Kind::Blob(1, 0), d)),
            Str => b.items.push((Kind::Str, d)),
            Tuple(fs) => fs.iter().try_for_each(|f| self.format(f, d, b))?,
            TupleArray { content, size } => {
                (0..*size).try_for_each(|_| self.format(content, d, b))?
            }
            Option(f) => {
                let body = self.block(|c, b| c.format(f, 0, b))?;
                b.items.push((Kind::Opt(body), d));
            }
            Seq(f) => {
                let body = self.block(|c, b| c.format(f, 0, b))?;
                if self.min(body) == 0 {
                    return Err(
                        "a vector of empty elements: five bytes could ask for 2^31 of them".into(),
                    );
                }
                let kind = match &self.blocks[body] {
                    Block { items, depth } if items.len() == 1 => match &items[0].0 {
                        Kind::Run(n, c) if c.is_empty() => Kind::Blob(*n, *depth),
                        Kind::Run(n, c) => Kind::VRun(*n, c.clone(), *depth),
                        _ => Kind::Vec(body),
                    },
                    _ => Kind::Vec(body),
                };
                b.items.push((kind, d));
            }
            Map { key, value } => {
                let body = self.block(|c, b| {
                    c.format(key, 0, b)?;
                    b.items.push((Kind::Key, 0));
                    c.format(value, 0, b)
                })?;
                if self.min(body) == 0 {
                    return Err("a map of empty entries".into());
                }
                b.items.push((Kind::Map(body), d));
            }
            Char | F32 | F64 => return Err("BCS has no such type".into()),
            Variable(_) => return Err("untraced type".into()),
            TypeName(name) => {
                if let Some(e) = self.exact.iter().find(|e| e.name == name) {
                    b.depth = b.depth.max(d + 1);
                    Self::fixed(
                        b,
                        1 + e.bytes as usize,
                        vec![(0, op::IS_BYTE, e.bytes as u32)],
                    );
                    return Ok(());
                }
                let reg = self.reg;
                let c = reg
                    .get(name)
                    .ok_or_else(|| format!("no type named {name}"))?;
                if !self.recursive.contains(name) {
                    return self.container(c, d, b);
                }
                let id = match self.named.get(name) {
                    Some(&id) => id,
                    None => {
                        self.named.insert(name.clone(), self.blocks.len());
                        self.block(|s, b| s.container(c, 0, b))?
                    }
                };
                b.items.push((Kind::Call(id), d));
            }
        }
        Ok(())
    }

    /// A lower bound on the bytes that a block takes.
    fn min(&self, id: usize) -> usize {
        self.blocks[id]
            .items
            .iter()
            .map(|(k, _)| match k {
                Kind::Run(n, _) => *n,
                Kind::Key => 0,
                Kind::Enum(ids) => 1 + ids.iter().map(|&i| self.min(i)).min().unwrap_or(0),
                _ => 1,
            })
            .sum()
    }

    /// Whether skipping it can take more than a constant number of steps.
    fn heavy(&self, k: &Kind) -> bool {
        match k {
            Kind::Vec(_) | Kind::Map(_) | Kind::Call(_) => true,
            Kind::Opt(i) => self.heavy_block(*i),
            Kind::Enum(is) => is.iter().any(|&i| self.heavy_block(i)),
            _ => false,
        }
    }
    fn heavy_block(&self, id: usize) -> bool {
        self.blocks[id].items.iter().any(|(k, _)| self.heavy(k))
    }

    fn emit(&self, root: usize) -> Result<(Vec<u32>, BTreeMap<String, u32>)> {
        let (mut out, mut at, mut todo) = (vec![], HashMap::new(), vec![root]);
        let mut patches = vec![];
        let run = |out: &mut Vec<u32>, code, n: usize, checks: &[(usize, u32, u32)]| {
            if n > 0xffff || checks.len() > 0xff {
                return Err("a fixed run is too long".to_string());
            }
            out.push(code | (n as u32) << 8 | (checks.len() as u32) << 24);
            out.extend(
                checks
                    .iter()
                    .map(|&(o, k, v)| (o as u32) << 16 | k << 8 | v),
            );
            Ok(())
        };
        while let Some(id) = todo.pop() {
            if at.contains_key(&id) {
                continue;
            }
            at.insert(id, out.len() as u32);
            let b = &self.blocks[id];
            let marked: Vec<usize> = (0..b.items.len().saturating_sub(1))
                .filter(|&i| self.heavy(&b.items[i].0))
                .collect();
            if b.depth > 0xffff || marked.len() > 0xffff {
                return Err("a block is too deep or has too many lists".into());
            }
            out.push(b.depth << 16 | marked.len() as u32);
            for (i, (k, d)) in b.items.iter().enumerate() {
                let body = |out: &mut Vec<u32>, patches: &mut Vec<(usize, usize)>, id| {
                    patches.push((out.len(), id));
                    out.push(0)
                };
                match k {
                    Kind::Run(n, c) => run(&mut out, op::RUN, *n, c)?,
                    Kind::VRun(n, c, deep) => {
                        let at = out.len();
                        run(&mut out, op::VRUN, *n, c)?;
                        out.insert(at + 1, d + deep);
                    }
                    Kind::Blob(n, deep) => {
                        if *n > 0xff_ffff {
                            return Err("an element of a vector is too long".into());
                        }
                        out.extend([op::BLOB | (*n as u32) << 8, d + deep])
                    }
                    Kind::Str => out.push(op::STR),
                    Kind::Key => out.push(op::KEY),
                    Kind::Vec(e) | Kind::Map(e) => {
                        let kind = if matches!(k, Kind::Map(_)) {
                            op::MAP
                        } else if self.heavy_block(*e) {
                            op::HEAVY
                        } else {
                            op::LIGHT
                        };
                        out.push(op::VEC | kind << 8);
                        body(&mut out, &mut patches, *e);
                        out.extend([self.min(*e) as u32, *d]);
                        todo.push(*e);
                    }
                    Kind::Opt(e) => {
                        out.push(op::OPT);
                        body(&mut out, &mut patches, *e);
                        out.push(*d);
                        todo.push(*e)
                    }
                    Kind::Call(e) => {
                        out.push(op::CALL);
                        body(&mut out, &mut patches, *e);
                        out.push(*d);
                        todo.push(*e)
                    }
                    Kind::Enum(es) => {
                        out.extend([op::ENUM | (es.len() as u32) << 8, *d]);
                        for &e in es {
                            body(&mut out, &mut patches, e);
                            todo.push(e)
                        }
                    }
                }
                if let Some(m) = marked.iter().position(|&m| m == i) {
                    out.push(op::MARK | (m as u32) << 8)
                }
            }
            out.push(op::RET);
        }
        for (p, id) in patches {
            out[p] = at[&id]
        }
        if out.len() > 0xffff {
            return Err("schema is over 65,535 words".into());
        }
        let calls = self
            .named
            .iter()
            .filter_map(|(n, id)| Some((n.clone(), *at.get(id)?)))
            .collect();
        Ok((out, calls))
    }
}

pub fn compile(reg: &Registry, root: &str, exact: &[Exact]) -> Result<Vec<u32>> {
    Ok(layout(reg, root, exact)?.0)
}

/// The table, and where it keeps the block of each recursive type. The proof's checker needs both.
pub fn layout(
    reg: &Registry,
    root: &str,
    exact: &[Exact],
) -> Result<(Vec<u32>, BTreeMap<String, u32>)> {
    for e in exact {
        match reg.get(e.name) {
            Some(ContainerFormat::NewTypeStruct(f)) if **f == Format::Bytes => {}
            _ => return Err(format!("{} isn't a byte string in the registry", e.name)),
        }
        if e.bytes > 127 {
            return Err(format!("{} is too long for an exact length", e.name));
        }
    }
    // An array of no elements takes no bytes, whatever it is of. Left in, it could make a type look recursive, and
    // `min` relies on every value of a recursive type taking a byte.
    let mut reg = reg.clone();
    for f in reg.values_mut() {
        let _ = f.visit_mut(&mut |f| {
            if matches!(f, Format::TupleArray { size: 0, .. }) {
                *f = Format::Unit
            }
            Ok(())
        });
    }
    let mut c = Compiler {
        reg: &reg,
        exact,
        recursive: recursive(&reg),
        blocks: vec![],
        named: HashMap::new(),
    };
    let id = c.block(|c, b| c.format(&Format::TypeName(root.into()), 0, b))?;
    c.emit(id)
}
