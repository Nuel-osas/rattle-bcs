"""Break the engine, the reader and the schema compiler on purpose, one line at a time, and say which tests notice.
Words after the command choose the breaks whose name holds them all."""
import subprocess, shutil, sys, os, re, queue
from concurrent.futures import ThreadPoolExecutor
R=os.path.dirname(os.path.dirname(os.path.abspath(__file__))); W=R+"/target/broken"
M=[
("nothing changed (the control)","core",None,None),
("engine: a bool of 2","core","if byte > 1 {","if byte > 2 {"),
("engine: a constant byte not compared","core","} else if byte != c & 0xff {","} else if false {"),
("engine: a tag one past the end","core","if tag >= arg {","if tag > arg {"),
("engine: depth 501","core","if depth + (head >> 16) > MAX_DEPTH","if depth + (head >> 16) > MAX_DEPTH + 1"),
("engine: depth of a packed list ignored","core","if n > 0 && depth + schema[pc + 1] > MAX_DEPTH { return Err(Error::Depth); } let bytes","let bytes"),
("engine: an empty list costs depth (our old bug)","core","if n > 0 && depth + schema[pc + 1] > MAX_DEPTH { return Err(Error::Depth); } let bytes","if depth + schema[pc + 1] > MAX_DEPTH { return Err(Error::Depth) } let bytes"),
("engine: longer forms of a length","core","if byte == 0 || value > u32::MAX as u64","if value > u32::MAX as u64"),
("engine: tags over 32 bits","core","if byte == 0 || value > u32::MAX as u64","if byte == 0"),
("engine: lengths up to 2^32","core","if n > MAX_LEN { Err(Error::Length) } else { Ok((n, at)) }","Ok((n, at))"),
("engine: text not checked","core","if core::str::from_utf8(&b[at..pos]).is_err()","if false"),
("engine: bytes left over","core","if pos == b.len() { Ok(used) }","if pos <= b.len() { Ok(used) }"),
("engine: the same key twice","core",">= b[start..pos]","> b[start..pos]"),
("engine: option byte 2 read as none","core","                    0 => pc += 3,","                    0 | 2 => pc += 3,"),
("engine: only the first of a run checked","core","for _ in 0..n {\n                    constants(&b[pos..pos + size], &schema[pc + 2..pc + 2 + checks])?;","for i in 0..n {\n                    if i == 0 { constants(&b[pos..pos + size], &schema[pc + 2..pc + 2 + checks])? }"),
("engine: a mark one byte late","core","tape[at] = pos as u32;","tape[at] = pos as u32 + 1;"),
("engine: list slots in the other order","core","let slot = (f.slots + 2 * f.left) as usize;","let slot = (f.slots + 2 * f.left ^ 2) as usize;"),
("reader: slots of a call's types","sui","slots: own + 2, n: c.length()","slots: own, n: c.length()"),
("reader: slots of a withdrawal's type","sui","at: c.at + 1, own: own + 2, }","at: c.at + 1, own }"),
("reader: slots of a vector's type","sui","at: c.at, own: own + 2, }","at: c.at, own }"),
("reader: lists back to front","sui","2 * n.checked_sub(i + 1)?","2 * { n.checked_sub(i + 1)?; i }"),
("reader: read only and writable swapped","sui","0 => Access::Immutable, 1 => Access::Mutable","1 => Access::Immutable, 0 => Access::Mutable"),
("reader: a nested result swapped","sui","_ => Argument::Nested(self.u16(), self.u16())","_ => { let j = self.u16(); Argument::Nested(self.u16(), j) }"),
("reader: budget and price swapped","sui","price: c.u64(), budget: c.u64()","budget: c.u64(), price: c.u64()"),
("reader: the older validity taken for the newer","sui","newer: tag == 3","newer: tag == 2"),
("reader: a short signing prefix","sui","hash(&[0, 0, 0], self.b)","hash(&[0, 0], self.b)"),
("reader: strange names not escaped","sui",'write!(f, "\\"{}\\"", self.0.escape_default())',"f.write_str(self.0)"),
("reader: u16 and u32 swapped in print","sui",'"u16", "u32", "u256",','"u32", "u16", "u256",'),
("reader: frozen address and its authority swapped","sui","seized_from: c.array(), seize_auth: c.array()","seize_auth: c.array(), seized_from: c.array()"),
("reader: a received object called owned","sui","_ => Input::Receiving(c.object())","_ => Input::Owned(c.object())"),
("reader: a system transaction runs on","sui","&self.b[2..self.tape[0] as usize]","&self.b[2..]"),
("schema: an exact length of two bytes","schema","if e.bytes > 127 {","if false {"),
("schema: an exact length for any type","schema","_ => return Err(format!(\"{} isn't a byte string in the registry\", e.name)),","_ => {}"),
("schema: an element too long for its word","schema","if *n > 0xff_ffff {","if false {"),
("schema: an empty array of itself","schema","if matches!(f, Format::TupleArray { size: 0, .. }) {","if false {"),
("schema: checks of merged fields not moved","schema","(o + *len, k, v)","(o, k, v)"),
("schema: the least size of an enum too big","schema","Kind::Enum(ids) => 1 + ids","Kind::Enum(ids) => 2 + ids"),
]
WORKERS=4
# Quicker to build; the checks are the same.
E={**os.environ,"CARGO_BUILD_JOBS":"3","CARGO_PROFILE_RELEASE_LTO":"off","CARGO_PROFILE_RELEASE_DEBUG":"0","CARGO_PROFILE_RELEASE_CODEGEN_UNITS":"16"}

def run(d,m):
    """Break one line in the copy `d`, run the tests, and mend it. Returns a line to print and whether it is as it should be."""
    name,crate,a,b=m; p=f"{d}/{crate}/src/lib.rs"; s=open(p).read()
    if a:
        new,n=re.subn(r"\s*".join(map(re.escape,a.split())),lambda _:b,s) # however the lines are broken
        assert n==1,(name,n); open(p,"w").write(new)
    r=subprocess.run(["cargo","test","--release","-q","--no-fail-fast","-p","bcs-lab","--test","edges","--test","reader","--test","schema"],cwd=d,env=E,capture_output=True,text=True); o=r.stdout+r.stderr
    open(p,"w").write(s)
    if "could not compile" in o: return f"{name}: the broken code doesn't compile\n{o[-2000:]}",False
    tests=sorted(set(re.findall(r"^    (\w+)$",o,re.M))); ok=bool(tests)==bool(a) and (r.returncode!=0)==bool(a)
    return "%-50s %s"%(name,", ".join(tests) if tests else ("NOT CAUGHT" if a else "nothing, rightly")),ok

shutil.rmtree(W,ignore_errors=True); first=W+"/0"; os.makedirs(first+"/spec/src")
for d in ["core","schema","sui","cli","lab"]: shutil.copytree(f"{R}/{d}",f"{first}/{d}")
for f in ["Cargo.toml","Cargo.lock","rust-toolchain.toml","spec/src/SuiTable.antt"]: shutil.copy(f"{R}/{f}",f"{first}/{f}")
line,ok=run(first,M[0]); print(line,flush=True); missed=0 if ok else 1
# The other copies start with what the first has built.
for i in range(1,WORKERS): shutil.copytree(first,f"{W}/{i}")
free=queue.Queue()
for i in range(WORKERS): free.put(f"{W}/{i}")
def one(m):
    d=free.get()
    try: return run(d,m)
    finally: free.put(d)
todo=[m for m in M[1:] if all(w in m[0] for w in sys.argv[1:])]
with ThreadPoolExecutor(WORKERS) as e:
    for line,ok in e.map(one,todo): print(line,flush=True); missed+=not ok
shutil.rmtree(W)
sys.exit(f"{missed} not as it should be" if missed else 0)
