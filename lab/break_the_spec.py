"""Break the spec, the engine and the checker of its tables on purpose, one rule at a time, and say what notices. Run the `spec` binary first."""
import subprocess, shutil, sys, os, json, re
from concurrent.futures import ThreadPoolExecutor
R=os.path.dirname(os.path.dirname(os.path.abspath(__file__))); W=R+"/target/mutants"
A=R+"/toolchain/rattle/antt/target/release/antt"
M=[
("nothing changed (the control)","Types",None,None),
("longer forms of a length allowed","Uleb","under b (some (zero , rest)) = none","under b (some (zero , rest)) = some (b - 128 , rest)"),
("a length byte over 255 allowed","Uleb","(cond (ltb b 256) (under b (decode k bs)) none)","(under b (decode k bs))"),
("the same key twice allowed","Types","before a [] = false","before a [] = true"),
("keys in any order","Types","before k l && rising (l ∷ ls)","rising (l ∷ ls)"),
("surrogates allowed in text","Text","ltb c 0xD800 ||","ltb c 0xE000 ||"),
("characters past 10FFFF allowed","Text","ltb c 0x110000)","ltb c 0x120000)"),
("overlong characters allowed","Text","cond (more b && leb 0x80 c)","cond (more b)"),
("text not checked","Types","utf8 (contents v)","true"),
("digest of any length","Types","eqb v.0.0 n","true"),
("depth 501 allowed","Types","codec names zero = codec_by (λ _. never)","codec names zero = codec_by (λ i. codec_by (λ _. never) (names i))"),
("option flag swapped","Types","cond b (codec_by t) empty","cond b empty (codec_by t)"),
("a tag past the last variant allowed","Types","variant end i = never","variant end i = empty"),
("2 read as true","Codec","flag_dec (suc (suc n) ∷ bs) = none","flag_dec (suc (suc n) ∷ bs) = some (true , bs)"),
("arrays one item too long","Types","codec_by (array n t) = rep n","codec_by (array n t) = rep (suc n)"),
("lengths up to 2^32","Uleb","len = below (2 ^ 31)","len = below (2 ^ 32)"),
("engine: depth 501 allowed","Engine","(leb (depth + word T body / 65536) 500)","(leb (depth + word T body / 65536) 501)"),
("engine: depth of packed lists ignored","Engine","deep (suc n) depth = ltb 500 depth","deep (suc n) depth = false"),
("engine: keys not compared","Engine","fresh (some p) k = before p k","fresh (some p) k = true"),
("engine: a full list called too short","Engine","cond (leb (n.0 * word T (pc + 2)) (length bs))","cond (ltb (n.0 * word T (pc + 2)) (length bs))"),
("engine: a frame left out too often","Engine","push next pc depth K = cond (eqb (word T next) 0)","push next pc depth K = cond (leb (word T next) 9)"),
("engine: 2 is a bool","Engine","meets two_way b = ltb b 2","meets two_way b = ltb b 3"),
("engine: option byte 2 read as none","Engine","do_opt (suc (suc b) ∷ bs) = stop false","do_opt (suc (suc b) ∷ bs) = go (pc + 3) depth bs K"),
("engine: a tag past the last variant","Engine","cond (ltb i.0 arg)","cond (leb i.0 arg)"),
("engine: bytes left over","Engine","back [] bs = stop (is_nil bs)","back [] bs = stop true"),
("engine: text not checked","Engine","cond (utf8 (take n.0 bs))","cond true"),
("engine: only the first element checked","Engine","runs i count size (suc n) bs = checks i count bs && runs i count size n (drop size bs)","runs i count size (suc n) bs = checks i count bs"),
("checker: an empty list costs depth (our old bug)","Fits","need_by N (name i) = N i\n","need_by N (name i) = N i\nneed_by N (vec t) = need_by N t\n"),
("checker: depth of a block not compared","Fits","eqb (word T b / 65536) need && returns","returns"),
("checker: least size not compared","Fits","leb (word T (pc + 2)) (lower names calls g t) && eqb","eqb"),
("checker: number of variants not compared","Fits","all_by end i (suc n) = false","all_by end i (suc n) = true"),
("checker: a map without its key check","Fits","after_key (some (at pc)) = when (is_op (op_at pc) key) (at (past (pc + 1)))","after_key (some (at pc)) = some (at pc)"),
("checker: any constant byte","Fits","same (is a) (is b) = eqb a b","same (is a) (is b) = true"),
]
shutil.rmtree(W,ignore_errors=True)
def run(i):
    name,f,a,b=M[i]; d=f"{W}/{i}"; shutil.copytree(R+"/spec",d+"/spec")
    j=json.load(open(d+"/spec/antt-project.json")); j["mounts"]={"native":R+"/toolchain/rattle/antt/lib/native","std":R+"/toolchain/rattle/antt/lib"}
    json.dump(j,open(d+"/spec/antt-project.json","w"))
    if a:
        p=f"{d}/spec/src/{f}.antt"; s=open(p).read(); assert s.count(a)==1,(name,s.count(a)); open(p,"w").write(s.replace(a,b))
    c=subprocess.run([A,"check","src"],cwd=d+"/spec",capture_output=True,text=True); o=c.stdout+c.stderr
    bad=sorted(set(re.findall(r"^src/(\w+)\.antt:\d+:\d+: (?!warning|note|DependsOn)",o,re.M)))
    if c.returncode: return name,"proof or example",f"exit {c.returncode}, errors in {', '.join(bad)}"
    n=0
    for lib in ["zoo%d"%k for k in (0,4,5,6,7)]+["sui0","sui7","run_zoo0","run_sui0","run_tree0"]:
        t=f"{d}/{lib}"; shutil.copytree(f"{R}/target/spec-check/{lib}",t)
        j=json.load(open(t+"/antt-project.json")); j["mounts"]={"bcs":d+"/spec","native":R+"/toolchain/rattle/antt/lib/native","std":R+"/toolchain/rattle/antt/lib"}
        json.dump(j,open(t+"/antt-project.json","w"))
        r=json.loads(subprocess.run([A,"report","src/Lib.antt"],cwd=t,capture_output=True,text=True).stdout)
        n+=sum(x["name"].startswith("case_") and x["status"]!="admitted" for x in r["declarations"])
    return name,"inputs" if n else ("NOT CAUGHT" if a else "nothing, rightly"),f"{n} verdicts differ"
with ThreadPoolExecutor(4) as e:
    missed=0
    for r in e.map(run,range(len(M))): print("%-50s %-18s %s"%r,flush=True); missed+=r[1]=="NOT CAUGHT" or (r[0]==M[0][0] and r[1]!="nothing, rightly")
shutil.rmtree(W)
sys.exit(f"{missed} not as it should be" if missed else 0)
