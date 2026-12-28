"""gen_shapes.py BINARY FIRST COUNT: random modules against a reference fixpoint, in several orders."""
import os,random,re,shutil,subprocess,sys
from concurrent.futures import ThreadPoolExecutor
B=os.path.abspath(sys.argv[1]); FIRST,COUNT=int(sys.argv[2]),int(sys.argv[3]); ORD=3
D=os.path.dirname(os.path.abspath(__file__))
FORM={'show':('Str','"end"'),'equals':('Bool','True'),'compare':('Ordering','Less'),'hash':('Int','1'),'convert':('T@','T@(n: 0)'),'cond':('Bool','True'),'dflt':('Int','1')}
LIB='''pub fn shownThere[T: Show](x: T) -> Str { x.show() }
pub fn deep[T: Show](xs: List[T]) -> Str { xs.map(shownThere).join("") }
'''
HEAD='''import std.io
import demo.lib

type Odd0(..Error, n: Int)
type Odd1(..Error, n: Int)

fn shown[T: Show](x: T) -> Str { x.show() }
fn both[T: Show, U: Ordered](x: T, y: U) -> Str { if y < y { x.show() } else { "" } }
fn hashed[T: Hash](x: T) -> Int { x.hash() }
fn same[T: Eq](x: T) -> Bool { x == x }
fn lacks[T: Show | Hash](x: T) -> Int { 1 }
fn nope[T: Show](x: T) -> Int { 1 }
fn solidly[T](x: T) -> Int where T is Solid { 1 }
fn purely(f: ((Int) -> Int is Pure)) -> Int { 1 }
fn sink[T](x: T) -> () { () }
'''
# way: (text, names overloads of, {form: (error?, effect?)})
WAYS={
 'interp':('"{T@(n: k)}"',[], {'show':(1,1)}),
 'interpl':('"{[T@(n: k)]}"',[], {'show':(1,1)}),
 'interpw':('"{W@(t: T@(n: k))}"',[], {'show':(1,1)}),
 'interpu':('"{u@(k)}"',[], {'show':(1,1)}),
 'bound':('shown(T@(n: k))',[], {'show':(1,1)}),
 'boundw':('shown(W@(t: T@(n: k)))',[], {'show':(1,1)}),
 'lib':('shownThere(T@(n: k))',[], {'show':(1,1)}),
 'libd':('deep([W@(t: T@(n: k))])',[], {'show':(1,1)}),
 'value':('[T@(n: k)].map(shown)',[], {'show':(1,1)}),
 'part':('W@(t: T@(n: k)).show()',['show'], {'show':(1,1)}),
 'nope':('nope(T@(n: k))',[], {'show':(1,0)}),
 'eq':('W@(t: T@(n: k)) == W@(t: T@(n: k))',['equals'], {'equals':(1,1)}),
 'eql':('[T@(n: k)] == [T@(n: k)]',['equals'], {'equals':(1,1)}),
 'same':('same(T@(n: k))',[], {'equals':(1,1)}),
 'lt':('W@(t: T@(n: k)) < W@(t: T@(n: k))',[], {'compare':(1,1)}),
 'min':('[T@(n: k), T@(n: k)].min()',[], {'compare':(1,1)}),
 'sort':('[T@(n: k), T@(n: k)].sort()',[], {'compare':(1,1)}),
 'hash':('W@(t: T@(n: k)).hash()',['hash'], {'hash':(1,1)}),
 'hashed':('hashed(T@(n: k))',[], {'hash':(1,1)}),
 'both':('both(T@(n: k), T@(n: k))',[], {'show':(1,1),'compare':(1,1)}),
 'conv':('T@(K@(n: k))',['convert'], {'convert':(0,1)}),
 'convn':('T@.convert(K@(n: k))',['convert'], {'convert':(0,1)}),
 'solid':('solidly(T@(n: k))',[], {}),
 'solidw':('solidly([W@(t: T@(n: k))])',[], {}),
 'solidu':('solidly([u@(k)])',[], {}),
 'pure':('purely({ y -> y + v@(k).t.n })',[], {}),
 'capt':('capt@(T@(n: k))',[], {}),
 'capp':('capp@(T@(n: k))',[], {}),
 'handler':('H@(n: k).n',[], {}),
 'either':('lacks(T@(n: k))',[], {'show':(2,0),'hash':(2,0)}),
}
def gen(seed):
    r=random.Random(seed)
    nt=r.choice([1,2,2,3]); fs=[]
    for t in range(nt):
        for form in FORM:
            if r.random()<(.25 if form in('cond','dflt') else .45): fs.append(dict(name=form,t=t))
    for i in range(r.choice([0,1,2,3])): fs.append(dict(name=f'p{i}',t=None))
    if not fs: fs.append(dict(name='show',t=0))
    shape={t:dict(cond=r.choice([None,None,'show','pure']),handler=r.random()<.5) for t in range(nt)}
    for i,f in enumerate(fs):
        if f['name']=='cond': shape[f['t']]['cond']='fn'
        if f['name']=='dflt': shape[f['t']]['dflt']=i
    has={(f['name'],f['t']) for f in fs}
    pe,pf,pu=r.choice([0,.15,.3]),r.choice([0,.15,.3]),r.choice([0,0,0,.15,.4])
    for f in fs:
        f['err']=r.choice([0,1]) if r.random()<pe else None
        f['io']=r.random()<pf; f['written']=r.random()>=pu
        f['ways']=[(w,r.randrange(nt)) for w in r.choices(list(WAYS),k=r.choice([0,1,1,2]))]
        f['ways']=[(w,t) for w,t in f['ways'] if w not in('conv','convn') or ('convert',t) in has]
        f['tail']=None
        if r.random()<.5:
            same=[g for g in fs if 'convert' not in (g['name'],f['name'])] if f['name']!='convert' else [f]
            same=[g for g in same if (FORM[g['name']][0] if g['t'] is not None else 'Str')==(FORM[f['name']][0] if f['t'] is not None else 'Str')]
            f['tail']=fs.index(r.choice(same))
        f['direct']=fs.index(r.choice(fs)) if r.random()<.3 else None
    return r,nt,fs,shape
def res(f):
    if f['name']=='convert': return f"T{f['t']}",f"T{f['t']}(n: 0)"
    return FORM[f['name']] if f['t'] is not None else ('Str','"end"')
def call(f,k): 
    if f['t'] is None: return f"{f['name']}({k})"
    if f['name']=='dflt': return f"dflt{f['t']}({k})"
    if f['name']=='convert': return f"convert(K{f['t']}(n: {k}))"
    a=f"T{f['t']}(n: {k})"
    if f['name']=='cond': return f"cond{f['t']}({a})"
    return f"{f['name']}({a}, {a})" if f['name'] in('equals','compare') else f"{f['name']}({a})"
def solve(fs,shape):
    at={(f['name'],f['t']):i for i,f in enumerate(fs) if f['t'] is not None}
    err=[set() if f['err'] is None else {f['err']} for f in fs]; io=[f['io'] for f in fs]
    edges=[set() for _ in fs]
    def fills(w,t):
        for form,(e,x) in WAYS[w][2].items():
            if (form,t) in at: yield at[form,t],e,x
    for i,f in enumerate(fs):
        for w,t in f['ways']:
            # A union of forms calls nothing; its first form asks for a type.
            edges[i]|={j for j,_,_ in fills(w,t) if w!='either' or fs[j]['name']=='show' and not fs[j]['written']}
            # The helpers are generic functions of the module, which name every overload.
            helper={'bound':['show'],'boundw':['show'],'value':['show'],'both':['show'],'hashed':['hash'],'same':['equals']}
            if w=='convn' or w=='conv': pass
            for n in WAYS[w][1]: edges[i]|={j for j,g in enumerate(fs) if g['name']==n and g['t'] in (t,None)}
        for j in (f['tail'],f['direct']):
            if j is not None: edges[i].add(j)
    while True:
        old=([set(e) for e in err],list(io))
        for i,f in enumerate(fs):
            if f['tail'] is not None: err[i]|=err[f['tail']]
            for j in (f['tail'],f['direct']):
                if j is not None: io[i]|=io[j]
            for w,t in f['ways']:
                for j,e,x in fills(w,t): io[i]|=bool(x and io[j])
        if old==(err,io): break
    def solid(t):
        c=shape[t]['cond']
        i=at.get(({'fn':'cond','show':'show'}.get(c),t))
        return i is None or not io[i]
    def tcodes(t):
        c=set(); d=shape[t].get('dflt'); k=shape[t]['cond']
        if d is not None:
            if io[d]: c.add('E0601')
            if err[d]: c.add('E0301')
        if k=='fn' and err[at['cond',t]]: c.add('E0301')
        if k=='show' and ('show',t) in at and err[at['show',t]]: c.add('E0526')
        return ','.join(sorted(c))
    def bad(w,t):
        if w in('solid','solidw','solidu'): return '' if solid(t) else 'E0506'
        if w=='pure': return ''
        k=list(fills(w,t))
        # a union of forms: show or hash good is enough; a derived one is good.
        if w=='either': return all((n,t) in at and err[at[n,t]] for n in('show','hash'))
        return any(e and err[j] for j,e,_ in k)
    reach=[]
    for i in range(len(fs)):
        seen=set(); p=list(edges[i])
        while p:
            j=p.pop()
            if j not in seen: seen.add(j); p+=edges[j]
        reach.append(seen)
    groups=[]
    for i in range(len(fs)):
        if i in reach[i]:
            g=frozenset(j for j in reach[i] if i in reach[j])
            if g not in groups: groups.append(g)
    missing=[m for m in (frozenset(j for j in g if not fs[j]['written']) for g in groups) if m]
    return err,io,bad,missing,tcodes,solid
def text(nt,fs,shape,order,front,err,io,bad,tcodes,solid):
    out=[HEAD]
    body=[]
    for t in range(nt):
        z=shape[t]; w={'fn':f' where cond{t}(this)','show':' where "{this}" != "zz"','pure':' where n > -99',None:''}[z['cond']]
        d=f', m: Int = dflt{t}(1)' if 'dflt' in z else ''
        c=tcodes(t)
        x=f"type T{t}(n: Int{d}){w} // @{c}\ntype W{t}(t: T{t})\ntype K{t}(n: Int)\nfn u{t}(k: Int) -> T{t} | Int {{ T{t}(n: k) }}\n"
        x+=f"fn v{t}(k: Int) -> W{t} {{ W{t}(t: T{t}(n: k)) }}\n"
        x+=f"fn capt{t}(a: T{t}) -> Int {{ [1].map({{ x -> x + a.n }}).count() }}\n"
        x+=f"fn capp{t}(a: T{t}) -> Int {{ purely({{ y -> y + a.n }}) }} // @{'' if solid(t) else 'E0701'}\n"
        ps=[i for i,f in enumerate(fs) if f['t'] is None]
        x+=f"distinct type H{t}(n: Int)"+(f" on Dispose {{ a -> sink(p{ps[t%len(ps)]-ps[0]}(if a.n < 2 {{ 0 }} else {{ a.n - 1 }})) }}" if z['handler'] and ps else '')+"\n"
        (body if t%2 else out).append(x)
    first=len(body)
    for i in order:
        f=fs[i]
        if f['t'] is None or f['name']=='dflt': ps,n='n: Int','n'
        else:
            ps=f"a: T{f['t']}, b: T{f['t']}" if f['name'] in('equals','compare') else f"a: {'K' if f['name']=='convert' else 'T'}{f['t']}"; n='a.n'
        ty,end=res(f)
        s=f"fn {f['name']+(str(f['t']) if f['name'] in('cond','dflt') else '')}({ps})"+(f" -> {ty}" if f['written'] else '')+" {\n"
        if f['io']: s+='  printLine("io")\n'
        if f['err'] is not None: s+=f"  if zero({n} - 9) {{ return Odd{f['err']}(n: 1) }}\n"
        s+=f"  let k = {n} - 1\n  if zero(k + 1) {{ return {end} }}\n"
        for q,(w,t) in enumerate(f['ways']):
            s+=f"  let x{q} = {WAYS[w][0].replace('@',str(t))} // @{(lambda b: b if isinstance(b,str) else 'E0526' if b else '')(bad(w,t))}\n"
        if f['direct'] is not None: s+=f"  let y = {call(fs[f['direct']],'k')}\n"
        s+='  '+(call(fs[f['tail']],'k') if f['tail'] is not None else end)+'\n}\n'
        body.append(s)
    tests=[]
    for i,f in enumerate(fs):
        tests.append(f"fn pure{i}() -> () is Pure {{\n  let r = {call(f,1)} // @{'E0601' if io[i] else ''}\n}}\n")
        tests.append(f"fn typed{i}() -> () {{\n  let r: {res(f)[0]} = {call(f,1)} // @{'E0301' if err[i] else ''}\n}}\n")
    if order[0]%2: body=body[first:]+body[:first]
    out+= tests+body if front else body+tests
    # What decides the base case names no function of a form.
    out.append('fn zero(n: Int) -> Bool { case n { 0 -> True _ -> False } }\n'.replace('{ 0','{\n  0').replace('True _','True\n  _').replace('False }','False\n}'))
    out.append('fn main() -> () {\n'+''.join(f"  let m{i} = {call(f,2)}\n" for i,f in enumerate(fs))+'  printLine("done")\n}\n')
    s='\n'.join(out)
    for t in range(nt):
        if 'dflt' in shape[t]: s=re.sub(rf'(?<!type )\bT{t}\(n: ([\w -]+)\)',rf'T{t}(n: \1, m: 0)',s)
    return s.replace('  printLine("done")',''.join(f'  let d{t} = T{t}(n: 2)\n' for t in range(nt))+'  printLine("done")')
def run(d,app):
    shutil.rmtree(d,ignore_errors=True); os.makedirs(d)
    open(d+'/package.crag','w').write('package demo 0.1\nruntime 0.0\nmain demo.app\n')
    open(d+'/app.crag','w').write(app); open(d+'/lib.crag','w').write(LIB)
    try: q=subprocess.run([B,'run'],cwd=d,capture_output=True,text=True,errors='replace',timeout=100,env={**os.environ,'CRAG_HOME':d+'/home'})
    except subprocess.TimeoutExpired: return 'HANG',{},[],''
    out=q.stdout+q.stderr
    found={}; heads=[]
    for m in re.finditer(r'^error\[(E\d{4})\]: (.*)\n\s*--> (\S+):(\d+):',out,re.M):
        found.setdefault(int(m[4]) if m[3]=='app.crag' else m[3]+m[4],set()).add(m[1]); heads.append((m[1],m[2]))
    st='ok' if q.returncode==0 else 'err' if heads and 'panicked' not in out else f'CRASH{q.returncode}'
    return st,found,heads,out
def go(seed):
    r,nt,fs,shape=gen(seed); err,io,bad,missing,tcodes,solid=solve(fs,shape); msgs=[]; prints=set(); kind=''
    for o in range(ORD):
        order=list(range(len(fs))); r.shuffle(order); front=r.random()<.5
        app=text(nt,fs,shape,order,front,err,io,bad,tcodes,solid); d=f'{D}/g/{os.path.basename(B)}/{seed}-{o}'
        st,found,heads,out=run(d,app)
        if missing:
            kind='missing'
            want=sorted(sorted(fs[j]['name']+(str(fs[j]['t']) if fs[j]['name'] in('cond','dflt') else '') for j in m) for m in missing)
            got=sorted(sorted(re.findall(r'`(\w+)`',h.rsplit(', so ',1)[-1])) for c,h in heads if c=='E0472')
            codes={c for c,_ in heads}
            ok=st=='err' and got==want and not codes&{'E0471','E0473'}
            prints.add(str(sorted((c,h) for c,h in heads if c!='E0472')))
            if not ok: msgs.append(f'{seed}-{o}: want missing {want} got {got} {sorted(codes)} {st}')
        else:
            want={i+1:set(m[1].split(',')) for i,l in enumerate(app.split('\n')) if (m:=re.search(r'// @(E[\dE,]+)',l))}
            kind='errors' if want else 'correct'
            if want!=found or st!=('err' if want else 'ok'): msgs.append(f'{seed}-{o}: {st} want-only { {k:v for k,v in want.items() if found.get(k)!=v} } found { {k:v for k,v in found.items() if want.get(k)!=v} }'+('' if st in('ok','err') else out[-400:]))
            if st=='ok': prints.add(out)
        if not msgs: shutil.rmtree(d,ignore_errors=True)
    if len(prints)>1: msgs.append(f'{seed}: ORDER {kind} '+' /// '.join(sorted(prints))[:600])
    return kind,msgs
n={}; bads=0
with ThreadPoolExecutor(3) as ex:
    for kind,msgs in ex.map(go,range(FIRST,FIRST+COUNT)):
        n[kind]=n.get(kind,0)+1; bads+=bool(msgs)
        for m in msgs: print(m,flush=True)
print(n,'bad',bads)
