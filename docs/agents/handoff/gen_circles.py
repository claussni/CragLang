"""gen_circles.py BINARY FIRST COUNT: programs correct by construction but for values that need themselves."""
import os,random,re,shutil,subprocess,sys
from concurrent.futures import ThreadPoolExecutor
D=os.path.dirname(os.path.abspath(__file__)); B=os.path.abspath(sys.argv[1]); first,count=int(sys.argv[2]),int(sys.argv[3])
def gen(seed):
    r=random.Random(seed); nf=r.randint(2,5); nt=r.randint(1,3); nv=r.randint(1,3); na=r.randint(0,2)
    F=[f'f{i}' for i in range(nf)]; fn=lambda: r.choice(F)
    use={}   # node -> nodes that run
    items=[]; types={}
    for t in range(nt):
        T=f'T{t}'; c=r.choice([None,'fn','val','pure','fn']); d=r.choice([None,'fn','val','clos']); h=r.choice([None,None,'fn','named','val']); s=r.random()<.3
        types[T]=dict(d=d,h=h,s=s); w=''; u=use[T]=set(); du=use[T+'.d']=set(); hu=use[T+'.h']=set()
        if c=='fn': f=fn(); w=f' where {f}(n) > -1'; u.add(f)
        if c=='val': v=r.randrange(nv); w=f' where n > v{v} - 99'; u.add(f'v{v}')
        if c=='pure': w=' where n > -99'
        fl='n: Int'
        if d=='fn': f=fn(); fl+=f', m: Int = {f}(0)'; du.add(f)
        if d=='val': v=r.randrange(nv); fl+=f', m: Int = v{v}'; du.add(f'v{v}')
        if d=='clos': f=fn(); fl+=f', m: ((Int) -> Int is Pure) = {{ y -> {f}(y - y) }}'; du.add(f)
        head='distinct type' if h or r.random()<.2 else 'type'; x=''
        if h=='fn': f=fn(); x=f'\n  on Dispose {{ a -> sink({f}(a.n - 1)) }}'; hu.add(f)
        if h=='val': v=r.randrange(nv); x=f'\n  on Dispose {{ a -> sink(a.n + v{v}) }}'; hu.add(f'v{v}')
        if h=='named': f=fn(); x=f'\n  on Dispose bye{t}'; hu.add(f); items.append(f'fn bye{t}(a: {T}) -> () {{ sink({f}(a.n - 1)) }}')
        if head!='type' and r.random()<.5: v=r.randrange(nv); x+=f'\n  on Embed {{ e: Str -> {T}(n: v{v}{", m: "+marg(d)+"" if d else ""}) }}'
        items.append(f'{head} {T}({fl}){w}{x}')
        if s: f=fn(); items.append(f'fn show(p: {T}) -> Str {{ "s{{{f}(p.n - 1)}}" }}'); use[T+'.s']={f}
        else: use[T+'.s']=set()
        if r.random()<.5: f=fn(); g=r.choice(['Invalid','StoreError','NotUtf8']); items.append(f'type E{t}(..{g}, k: Int) where {f}(k) > -1')
        if r.random()<.5: f=fn(); items.append(f'type K{t}(n: Int)\nfn convert(k: K{t}) {{ {f}(k.n) }}'); 
        if r.random()<.5: f=fn(); items.append(f'type S{t}(n: Int)\nfn size(k: S{t}) {{ {f}(k.n) }}')
    al=[]
    for a in range(na):
        f=fn(); v=r.randrange(nv); c=r.choice([f'{f}(this) > -1',f'this < v{v} + 99','this < 99']); use[f'A{a}']={f} if f+'(' in c else {f'v{v}'} if 'v' in c else set()
        items.append(f'type A{a} = Int where {c}'); al.append(f'A{a}')
    def build(u,k):
        T=r.choice(sorted(types)); z=types[T]; u.add(T); u.add(T+'.h'); give=z['d'] and r.random()<.5
        if z['d'] and not give: u.add(T+'.d')
        return T,f'{T}(n: {k}'+(f', m: {marg(z["d"])}' if give else '')+')'
    for i,f in enumerate(F):
        u=use[f]=set(); st=[]
        for q in range(r.randint(1,3)):
            k=r.choice(['call','val','build','show','solid','expr','pure','alias','atomic','c','conv','size','lift','list','capt'])
            x=f'x{q}'
            if k=='call': g=fn(); u.add(g); st.append(f'let {x} = {g}(n - 1)')
            if k=='val': v=r.randrange(nv); u.add(f'v{v}'); st.append(f'let {x} = v{v}')
            if k=='build': st.append(f'let {x} = {build(u,"n - 1")[1]}.n')
            if k=='show': T,e=build(u,"n - 1"); u.add(T+'.s'); st.append(f'let {x} = shown({e})' if False else f'let {x} = "{{{e}}}".byteCount()') if types[T]['d']!='clos' or types[T]['s'] else st.append(f'let {x} = 1')
            if k=='solid': T,e=build(u,"n - 1"); ok=not types[T]['h']; st.append(f'let {x} = solidly({e})' if ok else f'let {x} = {e}.n')
            if k=='expr': v=r.randrange(nv); u.add(f'v{v}'); st.append(f'let e{q}: Expr[((Int) -> Int is Pure)] = {{ y: Int -> y + v{v} }}\n  let {x} = e{q}(1)')
            if k=='pure': v=r.randrange(nv); g=fn(); u|={f'v{v}',g}; st.append(f'let {x} = purely({{ y -> v{v} + {g}(y - 5) }})')
            if k=='alias' and al: a=r.choice(al); u.add(a); st.append(f'let z{q} = {a}(n - 1)\n  let {x} = [1].map({{ y -> z{q} }}).count()')
            elif k=='alias': st.append(f'let {x} = 2')
            if k=='atomic': st.append(f'fn stored{q}(d: Dur[Int]) -> Int {{\n    let z = atomic {{ d.use() + n }}\n    [1].map({{ y -> z }}).count()\n  }}\n  let {x} = 3')
            if k=='c': st.append(f'fn named{q}() -> Int {{\n    let z = strerror(0)\n    [1].map({{ y -> z }}).count()\n  }}\n  let {x} = 3')
            if k=='conv': st.append(f'let {x} = {r.choice(["[1].map({ y -> Int8(n) }).count()","[1].map({ y -> Float.convert(n) }).count()","[Int8(3)].count()"])}'); 
            if k=='size': st.append(f'let {x} = {r.choice(["size(n)","size(1)","Int.size(n)"])}')
            if k=='lift': st.append(f'let z{q}: Int | Str = if n > 1 {{ 1 }} else {{ "a" }}\n  let {x} = size(z{q})')
            if k=='list': T,e=build(u,"n - 1"); st.append(f'let {x} = [{e}].count()')
            if k=='capt': T,e=build(u,"n - 1"); st.append(f'let z{q} = {e}\n  let {x} = [1].map({{ y -> y + z{q}.n }}).count()')
        p={'st':st,'n':len(st)}
        items.append((f,p))
    for v in range(nv):
        u=use[f'v{v}']=set(); k=r.choice(['lit','lit','f','b','bm','val']); 
        if k=='lit': e=f'"{{{v}}}".byteCount()'
        if k=='f': g=fn(); u.add(g); e=f'{g}({r.randint(0,2)})'
        if k in('b','bm'): e=build(u,str(r.randint(0,2)))[1]+'.n'
        if k=='val': w=r.randrange(nv); u.add(f'v{w}'); e=f'v{w} + 1'
        items.append(f'let v{v}{r.choice(["",": Int"])} = {e}')
    def reach(x,only=lambda y:True):
        seen=set(); p=[x]
        while p:
            for y in use.get(p.pop(),()):
                if y not in seen and only(y): seen.add(y); p.append(y)
        return seen
    fs=lambda y: y in F or y.endswith('.s')
    circ=[v for v in range(nv) if f'v{v}' in reach(f'v{v}')]
    out=[]
    for x in items:
        if isinstance(x,tuple):
            f,p=x; rec=f in reach(f,fs); res='' if not rec and r.random()<.5 else ' -> Int'
            x=f"fn {f}(n: Int){res} {{\n  if n < 1 {{ return {F.index(f)} }}\n  "+'\n  '.join(p['st'])+'\n  ('+' + '.join(f'x{q}' for q in range(p['n']))+') % 50 + 1\n}'
        out.append(x)
    return r,out,F,nv,circ
def marg(d): return '{ y -> y }' if d=='clos' else '7'
HEAD='import std.io\nimport std.transport\nimport std.c\nimport cLib("c").{ strerror(n: CInt) -> Str }\n'
def go(seed):
    r,items,F,nv,circ=gen(seed); outs=[]; bad=''
    fixed='''fn sink(x: Int) -> () { () }
fn solidly[T](x: T) -> Int where T is Solid { 1 }
fn purely(f: ((Int) -> Int is Pure)) -> Int { f(1) }
fn size(n: Int) -> Int { n }
fn size(n: Str) -> Int { 4 }'''.split('\n')
    main='fn main() -> () {\n  printLine("{'+' + '.join([f'{f}(2)' for f in F]+[f'v{v}' for v in range(nv)])+'}")\n}'
    for o in range(3):
        its=items+fixed; 
        if o: random.Random(seed*7+o).shuffle(its)
        if o==1: its=[main]+its
        else: its=its+[main]
        d=f'{D}/g2/{os.path.basename(B)}/{seed}-{o}'; shutil.rmtree(d,ignore_errors=True); os.makedirs(d)
        open(d+'/package.crag','w').write('package demo 0.1\nruntime 0.0\nmain demo.app\nnative c "libc.so.6"\n'); open(d+'/sbom.crag','w').write('native demo c "libc.so.6"\n')
        s=HEAD+'\n'.join(its)+'\n'; open(d+'/app.crag','w').write(s)
        try: q=subprocess.run([B,'run'],cwd=d,capture_output=True,text=True,timeout=90,errors='replace',env={**os.environ,'CRAG_HOME':d+'/home'})
        except subprocess.TimeoutExpired: q=subprocess.CompletedProcess([],99,'','HANG')
        t=q.stdout+q.stderr; L=s.split('\n')
        codes=re.findall(r'error\[(E\d+)\][^\n]*\n\s*--> ([^:]*):(\d+):(\d+)',t)
        got=sorted((c,f if f!='app.crag' else L[int(l)-1],k) for c,f,l,k in codes)
        cs={c for c,*_ in codes}
        if 'E0901' in t or 'panicked' in t or 'HANG' in t: bad+=f' o{o}:CRASH'
        elif circ and cs-{'E0471'}!={'E0473'}: bad+=f' o{o}:want E0473 got {sorted(cs)}'
        elif not circ and q.returncode: bad+=f' o{o}:want ok got {sorted(cs) or t[-150:]}'
        outs.append((got,q.stdout if not codes else ''))
        if not q.returncode or circ: shutil.rmtree(d+'/home',ignore_errors=True)
    if not(outs[0]==outs[1]==outs[2]): bad+=' ORDER'
    return seed,bad,bool(circ)
n=c=0
with ThreadPoolExecutor(4) as p:
    for seed,bad,k in p.map(go,range(first,first+count)):
        c+=k
        if bad: n+=1; print(seed,bad,flush=True)
print(f'{n} of {count} wrong; {c} with a circle')
