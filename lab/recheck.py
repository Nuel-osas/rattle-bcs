"""Check every proof again with `antt-core`, a second program that never sees the source files: only the finished terms.
On Linux its kernel is AnTT's proved one. That one runs nowhere else, so elsewhere this uses AnTT's main kernel."""
import json, os, platform, re, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
R=os.path.dirname(os.path.dirname(os.path.abspath(__file__))); A=R+"/toolchain/rattle/antt/target/release/"; O=R+"/target/recheck"
THEOREMS=["round_trip","one_form","same_bytes","same_value","accepts_iff","engine_right","sui_engine_right"]
KERNEL="proved" if platform.system()=="Linux" else "new"
shutil.rmtree(O,ignore_errors=True); os.makedirs(O)

def antt(*args):
    r=subprocess.run([A+"antt",*args],capture_output=True,text=True)
    if r.returncode: sys.exit(f"antt {args[0]} failed\n{r.stderr}")
    return r.stdout
# Each module with all that it uses, in an order that has what is used first.
top=R+"/spec/src/Lib.antt"
files=[m["file"] for m in json.loads(antt("report",top))["modules"] if m["name"]!="bcs"]+[top]
def write(i):
    with open(f"{O}/{i:03}.core.antt","w") as f: f.write(antt("print",files[i]))
    return f.name
with ThreadPoolExecutor(4) as e: texts=[t for t in e.map(write,range(len(files))) if os.path.getsize(t)]

def check(name):
    r=subprocess.run([A+"antt-core","--kernel",KERNEL,"--allow-native-ext","nat","--show",name,*texts],capture_output=True,text=True)
    return r.returncode,(r.stdout+r.stderr).strip().split("\n")
for t in THEOREMS:
    code,out=check("bcs."+t); rests=[l for l in out if l.startswith("-- it rests on")]
    print(f"{t}: {out[-1]}; {rests[-1][3:] if rests else 'nothing shown'}",flush=True)
    if code or out[-1]!="passed" or not rests or not rests[-1].endswith("axioms: none"): sys.exit("\n".join(out[-5:]))

# The control: let a transaction have two versions where Sui has one, and the last theorem is false and has to be refused.
# (A word that only counts slots of the index can change freely: the theorem leaves the index out.)
table=next(t for t in texts if '"bcs.SuiTable.words" =' in open(t).read())
s=open(table).read(); at=s.index('"bcs.SuiTable.words" ='); body=re.sub(r"\\nat 263\b",r"\\nat 519",s[at:],count=1)
if body==s[at:]: sys.exit("the control changed nothing")
open(table,"w").write(s[:at]+body)
code,out=check("bcs.sui_engine_right")
print("with one word of the table changed:","refused, rightly" if code==1 else f"exit {code}")
if code!=1: sys.exit("\n".join(out[-5:]))
print(f"{len(files)} modules, checked with the {'proved' if KERNEL=='proved' else 'main'} kernel")
shutil.rmtree(O)
