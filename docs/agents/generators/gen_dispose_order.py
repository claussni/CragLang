# Order model for rulings 34 to 36 and 53 to 55: exact output in four modes.
# gen_dispose_order.py SEED DIR BINARY [more [parent]]: one program; prints ok or the difference.
# Without `more`, a seed gives the program it always gave. With it, variables with every form of update (ruling 56,
# §6.7), three calls inside each other with values of their own, and traps in the innermost of them are put
# into that program, by random numbers of their own. With `parent` too, most of the variables are declared
# as the parent of what they hold. `update` then keeps the type of the value (§6.7.1); a compiler that
# builds the declared type loses the dispose handler, and its seeds differ by that.
import random,sys,os,subprocess,shutil
PRE='''import std.io
import std.task
import std.time
type F(..Signal, n: Int)
type Refused(..Error)
pub opaque type V(n: Int, k: Int) is Immediate on Dispose gone
fn gone(v: V) -> () {
  printLine("- {v.n}")
  if v.k == 1 { emit F(n: v.n) }
  if v.k == 2 { let z = none(1)[3] }
  if v.k == 3 { let r = atomic { dr(v.n + 1000, 1)
      on F { s -> printLine("own {s.n}") }
      dr(v.n + 2000, 1)
      emit F(n: v.n + 3000)
      7 }
    printLine("+ {v.n} {r}") }
  if v.k == 4 { all { g -> g.start { -> emit F(n: v.n) } } }
  if v.k == 5 { on Trap { t -> () }
    atomic { dr(v.n + 1000, 0)
      let z = none(1)[3] } }
}
fn none(n: Int) -> List[Int] { if n == 99 { [1] } else { [] } }
fn see(v: V) -> Int { v.n }
fn spins(r: Int) -> Int {
  var x = 0
  for i in 1..r { for j in 1..10000 { x = (x * 31 + j) % 1000003 } }
  x
}
fn dr(n: Int, k: Int) -> () { let u = see(V(n: n, k: k)) }
fn tp(v: V) -> () { printLine("T {v.n}") }
fn give(n: Int, k: Int, b: Int) -> V {
  let v = V(n: n, k: k)
  on F { s -> printLine("gv {s.n}") }
  let w = V(n: n + 7000, k: 1)
  if see(w) == b { return w }
  if b > 0 { return v }
  let z = V(n: n + 8000, k: k)
  let y = see(z)
  z
}
fn bump(a: Ref[Int], k: Int) -> () { a.update { n -> n + k } }
'''
MORE='''type P(m: Int)
pub opaque type W(..P, n: Int, k: Int) is Immediate on Dispose goneW
fn goneW(v: W) -> () { goes(v.n + v.m * 300000, v.k) }
GOES
fn mk(n: Int, to: Int) -> Int {
  emit F(n: n)
  to
}
fn in3(xs: List[V], n: Int, k: Int, t: Int) -> Int {
  let v = V(n: n, k: k)
  if t == 1 { let z = none(1)[3] }
  xs.count() + v.n
}
fn in2(xs: List[V], n: Int, k: Int, t: Int) -> Int {
  let v = V(n: n + 7000, k: k)
  let p = in3([v], n + 8000, k, 0)
  let q = in3(xs, n, k, t)
  p + q + v.n
}
fn in1(n: Int, k: Int, t: Int) -> Int {
  let xs = [V(n: n + 9000, k: k)]
  let w = V(n: n + 6000, k: 1)
  let r = in2(xs, n, k, t)
  r + w.n + xs.count()
}
'''
i_=PRE.index('fn gone(v: V)'); j_=PRE.index('fn none(')
MORE=MORE.replace('GOES',PRE[i_:j_].replace('gone(v: V)','goes(n: Int, k: Int)').replace('v.n','n').replace('v.k','k').strip())
# The forms of update: what the source says, whether it asks `mk` for the number, what the new value is.
FORMS={'field':('{x}.update(m: mk({i}, {m}))',1,'same'),'change':('{x}.update(m: _ + 1)',0,'next'),
  'asked':('{x}.update(m: {{ m -> mk({i}, {m}) }})',1,'same'),'spread':('W(..{x}, m: mk({i}, {m}))',1,'same'),
  'parent':('P(..{x}, m: mk({i}, {m}))',1,'none'),'new':('W(m: mk({i}, {m}), n: {i}, k: 1)',1,'new'),
  'if':('if none(1).count() == 0 {{ {x}.update(m: mk({i}, {m})) }} else {{ {x} }}',1,'same'),
  'kept':('if none(1).count() == 1 {{ {x}.update(m: 9) }} else {{ {x} }}',0,'kept'),
  'trap':('{x}.update(m: mk({i}, none(1)[3]))',0,'trap')}
class Trap(Exception): pass
class Cancel(Exception): pass
class Ret(Exception): pass
class Hd(tuple): pass
class G:
    def __init__(s,seed):
        s.r=random.Random(seed); s.n=0; s.f=[]; s.left=70; s.traps=s.r.random()<.5; s.slow=False; s.open=0; s.fr=0; s.q=random.Random(seed*7919+1)
    def id(s): s.n+=1; return s.n
    def noret(s,f,*a):
        x,s.fr=s.fr,0; b=f(*a); s.fr=x
        return b
    def frame(s,*a):
        o,s.open=s.open,0; f,s.fr=s.fr,1
        b=s.block(*a); s.open=o; s.fr=f
        return b
    def caps(s,held):
        r=s.r
        if r.random()<.45: return []
        c=[(s.id(),r.choice([0,1,1,3,5]))] if r.random()<.8 else []
        if held and r.random()<.85: c.append((r.choice(held),None))
        return c
    def block(s,d,tx,infn):
        r=s.r; o=[]; held=[]
        if s.left>0 and r.random()<.35:
            i=s.id(); held.append(i); s.open+=1; o.append(('hold',i,r.choice([1,1,3])))
            while s.n%3==2: s.n+=1
            o.append(('on',s.id(),r.choice([0,1]),False,False,[]))
            o.append(('on',s.id(),0,False,False,[(i,None)]))
        for _ in range(r.randint(2,6)):
            s.left-=1; c=r.random()
            if s.left<0: c=.1
            if c<.32: o.append(('drop',s.id(),r.choice([0,1,1,2,3,4,5])))
            elif c<.42: o.append(('emit',s.id(),r.choice(['','ok ','retry ','fail ','fail '] if tx else [''])))
            elif c<.52: o.append(('on',s.id(),r.choice([0,0,0,1,1,2,3,4]),infn and s.traps and r.random()<.4,r.random()<.4,s.caps(held)))
            elif c<.62:
                i=s.id(); held.append(i); s.open+=1; o.append(('hold',i,r.choice([0,1,1,3]))+((r.choice([0,1,2]),) if r.random()<.35 else ()))
            elif c<.64: o.append(('bump',))
            elif c<.67 and s.fr and r.random()<.6: o.append(('ret',)); break
            elif c<.72 and d>0: o.append((r.choice(['blk','if','task'] if not tx else ['blk','if']),s.id(),None)); k=o[-1]; o[-1]=(k[0],k[1],s.frame(d-1,False,False) if k[0]=='task' else s.block(d-1,tx,infn))
            elif c<.84 and d>0: o.append(('atomic',s.id(),s.noret(s.block,d-1,True,infn),r.random()<.35,(s.id(),r.choice([0,1,1,3])) if not tx and r.random()<.5 else None))
            elif c<.89: o.append(('upd',s.id(),[y for y in s.noret(s.block,0,True,infn) if y[0] not in('bump','atomic','call','loop','upd')],r.random()<.4))
            elif c<.95 and d>0: o.append(('call',s.id(),s.frame(d-1,tx,True),(s.id(),r.choice([0,1,1,3])) if not tx and r.random()<.5 else None))
            elif c<.98 and d>0: o.append(('loop',s.id(),s.block(d-1,tx,infn)))
        if infn and s.traps and r.random()<.3: o.append(('trap',))
        s.open-=len(held)
        if more: s.extra(o,infn)
        for i in reversed(held):
            if r.random()<.5: o.insert(max(j for j,y in enumerate(o) if y[0]=='hold' and y[1]==i)+1,('fin',i))
        return o
    def extra(s,o,infn):
        q=s.q; end=next((j for j,y in enumerate(o) if y[0] in('trap','ret')),len(o)); traps=infn and s.traps
        for _ in range(q.choice([0,0,1,1,2])):
            if s.n>400: return
            i=s.id()
            if q.random()<.35: x=('nest',i,q.choice([0,1,1,3,5]),traps and q.random()<.3)
            else:
                base=q.random()<PARENT; fs=['field','change','asked','new','if','kept']+(['parent'] if base else ['spread'])
                x=('var',i,q.choice([0,1,1,3]),base,[(q.choice(fs),s.id()) for _ in range(q.randint(1,3))])
                if 'parent' in [f for f,_ in x[4]]: # a plain P has no more to update but by another value
                    n=[f for f,_ in x[4]].index('parent'); x[4][n+1:]=[('new',j) for _,j in x[4][n+1:]]
                if traps and q.random()<.25: x[4].append(('trap',s.id()))
            o.insert(q.randint(0,end),x); end+=1
    def src(s,b,ind):
        p='  '*ind; o=[]
        for x in b:
            k=x[0]
            if k=='drop': o.append(f'{p}dr({x[1]}, {x[2]})')
            elif k=='emit': o.append(f'{p}emit {x[2]}F(n: {x[1]})')
            elif k=='on':
                K=x[1]*100000; q=f'{p}  '
                two=lambda ind: f'{ind}dr(s.n + {K}, 1)\n{ind}emit F(n: s.n + {K+50000})'
                act=['',f'\n{q}dr(s.n + {K}, 1)',
                  f'\n{q}let z = atomic {{\n{two(q+"  ")}\n{q}  1\n{q}}}',
                  f'\n{q}ref u = 0\n{q}u.update {{ v ->\n{two(q+"  ")}\n{q}  v + 1\n{q}}}',
                  f'\n{q}ext e = 0\n{q}e.update {{ v ->\n{q}  let z = atomic {{\n{two(q+"    ")}\n{q}    1\n{q}  }}\n{q}  v + z\n{q}}}'][x[2]]
                slow=f'\n{q}if s.n == 777 {{\n{q}  begun.update {{ x -> True }}\n{q}  sleep(millis(5000))\n{q}}}' if s.slow and ind>2 else ''
                if x[4]: o.append(f'{p}let q{x[1]} = "a counted text that is long {{none(1).count()}}"')
                cap=f'\n{q}if q{x[1]}.byteCount() == 3 {{ printLine(q{x[1]}) }}' if x[4] else ''
                for i,kk in x[5]:
                    if kk is not None: o.append(f'{p}let v{i} = V(n: {i}, k: {kk})')
                cap+=''.join(f'\n{q}if v{i}.n == 0 {{ printLine("never") }}' for i,kk in x[5])
                t_=(f'{p}on F {{ s ->\n{q}printLine("h{x[1]} {{s.n}}")'+cap+slow+act+(f'\n{q}bump(a, [0, 0, 0][if s.n % 3 == 0 {{ 3 }} else {{ 0 }}])' if x[3] else '')+f'{cap}\n{p}}}')
                if x[1]%3!=0:
                    t_=t_.replace('on F { s ->',f'let g{x[1]} = {{ s: F ->',1); o.insert(len(o) if x[4] or x[5] else 0,t_); t_=f'{p}on F g{x[1]}'
                o.append(t_)
            elif k=='hold': o.append(f'{p}let v{x[1]} = V(n: {x[1]}, k: {x[2]})' if len(x)<4 else f'{p}let v{x[1]} = give({x[1]}, {x[2]}, {[0,1,x[1]+7000][x[3]]})')
            elif k=='nest': o.append(f'{p}let n{x[1]} = in1({x[1]}, {x[2]}, {1 if x[3] else 0})')
            elif k=='var':
                o.append(f'{p}var x{x[1]}: {"P" if x[3] else "W"} = W(m: 0, n: {x[1]}, k: {x[2]})')
                for m_,(f,j) in enumerate(x[4],1): o.append(f'{p}x{x[1]} = '+FORMS[f][0].format(x=f'x{x[1]}',i=j,m=m_))
                o.append(f'{p}let y{x[1]} = x{x[1]}.m')
            elif k=='fin': o.append(f'{p}let w{x[1]} = see(v{x[1]})')
            elif k=='ret': o.append(f'{p}return 1' if ind==1 else f'{p}if none(1).count() == 0 {{ return 1 }}')
            elif k=='blk': o.append(f'{p}let b{x[1]} = {{\n{s.src(x[2],ind+1)}\n{p}  1\n{p}}}')
            elif k=='if': o.append(f'{p}if none(1).count() == 0 {{\n{s.src(x[2],ind+1)}\n{p}}}')
            elif k=='task': o.append(f'{p}all {{ g{x[1]} -> g{x[1]}.start {{ ->\n{s.src(x[2],ind+1).replace("return 1","return ()")}\n{p}  () }} }}')
            elif k=='bump': o.append(f'{p}bump(a, 1)')
            elif k=='trap': o.append(f'{p}let t{ind} = none(1)[3]')
            elif k=='atomic':
                v=x[4]
                if v: o.append(f'{p}let o{v[0]} = V(n: {v[0]}, k: {v[1]})')
                o.append(f'{p}let r{x[1]} = atomic {{\n{s.src(x[2],ind+1)}\n'+(f'{p}  let w{v[0]} = see(o{v[0]})\n' if v else '')+f'{p}  if none(1).count() == {0 if x[3] else 1} {{ Refused }} else {{ 1 }}\n{p}}}')
            elif k=='upd': o.append(f'{p}ref u{x[1]} = 0\n{p}let r{x[1]} = u{x[1]}.update {{ q ->\n{s.src(x[2],ind+1)}\n{p}  if none(1).count() == {0 if x[3] else 1} {{ Refused }} else {{ q + 1 }}\n{p}}}')
            elif k=='call':
                sl,s.slow=s.slow,False; tv=x[3]; s.f.append(f'fn f{x[1]}(a: Ref[Int]) -> Int {{\n'+(f'  let v{tv[0]} = V(n: {tv[0]}, k: {tv[1]})\n' if tv else '')+f'  on Trap {{ t -> '+(f'\n    tp(v{tv[0]})\n    ' if tv else '')+f'2 }}\n{s.src(x[2],1)}\n  1\n}}\n'); s.slow=sl; o.append(f'{p}let c{x[1]} = f{x[1]}(a)\n{p}bump(a, c{x[1]})')
            elif k=='loop': o.append(f'{p}for k{x[1]} in 1..2 {{\n{s.src(x[2],ind+1)}\n{p}}}')
        return '\n'.join(o)
# model
class M:
    def __init__(m): m.out=[]; m.H=[]; m.tx=0; m.log=[]; m.a=0; m.hold=[]
    def signal(m,n,H):
        if not H: return
        tag,dr,base,tr=H[-1]
        m.out.append(f'h{tag} {n}' if tag not in ('own','gv') else f'{tag} {n}')
        if n==777: raise Cancel
        if tag not in ('own','c','gv') and dr:
            m.gone(n+tag*100000,1,H[:base])
            if dr>1: m.signal(n+tag*100000+50000,H[:base])
        if tr and n%3==0: raise Trap
    def gone(m,n,k,H):
        m.out.append(f'- {n}')
        try:
            if k==1: m.signal(n,H)
            if k==3:
                own=H+[('own',0,len(H),False)]
                m.gone(n+1000,1,H); m.gone(n+2000,1,own); m.signal(n+3000,own); m.out.append(f'+ {n} 7')
            if k==4: m.signal(n,H)
            if k==5: m.gone(n+1000,0,H)
        except Trap: pass
    def drop(m,n,k,H):
        if m.tx: m.log.append(['d',n,k,list(H)])
        else: m.gone(n,k,list(H))
    def undo(m,n):
        while len(m.hold)>n:
            y=m.hold.pop()
            if y[0]=='v': m.drop(y[1],y[2],y[3])
    def flush(m):
        L,m.log=m.log,[]; t=c=False
        while L:
            e=L.pop(0)
            if e[0]=='d': m.gone(*e[1:])
            else:
                assert e[2] is None
                try: m.signal(e[1],e[3])
                except Trap: t=True
                except Cancel: c=True
        if c: raise Cancel
        if t: raise Trap
    def end(m,at,ok):
        m.tx-=1; keep=[]; good=('retry',) if ok==2 else ('','ok') if ok else ('fail',)
        todo=m.log[at:]
        while todo:
            e=todo.pop(0)
            if e[0]=='s' and e[2] is not None:
                q=e[2]
                if ok and m.tx: pass
                elif q in good: e[2]=None
                elif q=='retry' and m.tx: pass
                else: continue
            keep.append(e)
        m.log[at:]=keep
        if not m.tx: m.flush()
    def run(m,b,base=None):
        base=len(m.H) if base is None else base; start=len(m.H); hs=len(m.hold)
        for x in b:
            k=x[0]
            if k=='drop': m.drop(x[1],x[2],m.H)
            elif k=='emit':
                if m.tx: m.log.append(['s',x[1],x[2].strip(),list(m.H)])
                else: m.signal(x[1],list(m.H))
            elif k=='on':
                h=Hd((x[1],x[2],base,x[3]))
                for i,kk in x[5]:
                    if kk is not None: m.hold.append(('v',i,kk,list(m.H)))
                m.hold.append(('h',h)); m.H.append(h)
            elif k=='hold':
                i,kk=x[1],x[2]
                if len(x)>3:
                    g=list(m.H)+[Hd(('gv',0,len(m.H),False))]
                    if x[3]==2: m.drop(i,kk,m.H); i,kk=i+7000,1
                    else:
                        m.drop(i+7000,1,g)
                        if x[3]==0: m.drop(i,kk,m.H); i+=8000
                m.hold.append(('v',i,kk,list(m.H)))
            elif k=='nest':
                i,kk=x[1],x[2]; H=list(m.H)
                for n,kn in((i+8000,kk),(i,kk),(i+7000,kk),(i+6000,1),(i+9000,kk)): m.drop(n,kn,H)
                if x[3]: raise Trap
            elif k=='var':
                H=list(m.H); at=len(m.hold); v=(x[1],x[2]); num=0; m.hold.append(('v',*v,H))
                for m_,(f,j) in enumerate(x[4],1):
                    kind=FORMS[f][2]
                    if kind=='trap': raise Trap
                    if kind=='kept': continue
                    if FORMS[f][1]:
                        if m.tx: m.log.append(['s',j,'',H])
                        else: m.signal(j,H)
                    old=m.hold[at]; num=num+1 if kind=='next' else m_
                    if kind=='new': v=(j,1)
                    m.hold[at]=('none',) if kind=='none' else ('v',v[0]+num*300000,v[1],H)
                    if old[0]=='v': m.drop(*old[1:])
            elif k=='fin': pass
            elif k=='bump': m.a+=1
            elif k=='trap': raise Trap
            elif k=='ret': raise Ret
            elif k in('blk','if'): m.run(x[2])
            elif k=='task':
                H=list(m.H); hn=len(m.hold)
                try: m.run(x[2])
                except Ret: m.undo(hn)
                m.H=H
            elif k=='call':
                H,m.H=m.H,list(m.H); hn=len(m.hold); tv=x[3]
                if tv: m.hold.append(('v',tv[0],tv[1],list(m.H)))
                hi=len(m.hold)
                try: m.run(x[2]); m.a+=1
                except Ret: m.a+=1
                except Trap:
                    m.undo(hi); m.a+=2
                    if tv: m.out.append(f'T {tv[0]}')
                m.undo(hn)
                m.H=H
            elif k=='loop':
                for _ in range(2): m.run(x[2])
            elif k in('atomic','upd'):
                v=x[4] if k=='atomic' else None; hh=list(m.H)
                if v: m.hold.append(('v',v[0],v[1],hh))
                m.tx+=1; a=m.a; at=len(m.log)
                try: m.run(x[2])
                except Trap: m.a=a; m.end(at,False); raise
                if x[3] or len(x)>5: m.a=a
                m.end(at,x[5] if len(x)>5 else not x[3])
        m.undo(hs); del m.H[start:]
seed,d,bin_=int(sys.argv[1]),sys.argv[2],sys.argv[3]
more='more' in sys.argv[4:]; PARENT=.6 if 'parent' in sys.argv[4:] else 0
g=G(seed); body=g.block(4,False,False)
while g.n<10: g.left=60; body+=[('loop',g.id(),g.block(4,False,False))]
NEVER='        on Trap { t -> printLine("never")\n          1 }\n'
can=g.r.random()<.6; g.left=30
if can:
    r=g.r; g.slow=True; way=r.choice(['commit','trap','stop','retry','fail'])
    cb=g.block(2,True,False); at=next((i for i,y in enumerate(cb) if y[0]=='fin'),len(cb))
    cb.insert(r.randint(0,at),('emit',777,{'commit':r.choice(['','ok ']),'retry':'retry '}.get(way,'fail ')))
    if way in('trap','stop'): cb.insert(next((i for i,y in enumerate(cb) if y[0]=='fin'),len(cb)),('trap',))
    v=(g.id(),r.choice([0,1,3]))
    ex={'commit':(False,v),'fail':(True,v),'retry':(False,v,2)}.get(way,(False,v))
    m=M(); m.H=[('c',0,0,False)]
    outer=g.block(1,False,False); fin=[y for y in outer if y[0]=='fin']; outer=[y for y in outer if y[0]!='fin']
    try: m.run(outer+[('atomic',0,cb)+ex],0); assert 0
    except Cancel:
        m.undo(0)
    can=m.out; ca=m.a
    at_=g.src([('atomic',0,cb)+ex],4)
    if way=='retry':
        at_=at_.replace('atomic {','atomic {\n        let o = other.use()',1); k=at_.rindex('          if none(1)'); at_=at_[:k]+'          let sp = spins(300 + o - o)\n          bump(a, 1 + sp - sp)\n'+at_[k:]
    cs="""  ref begun: Bool = False
  ref over: Bool = False
  ref other = 0
  all { h ->
    h.start { -> for i in 1..60000 { if not over.use() { other.update { n -> n + 1 }
      sleep(millis(1)) } } }
    let won = firstResult[Int] { f ->
      f.start { ->
        on F { s -> printLine("hc {s.n}")
          if s.n == 777 {
            begun.update { x -> True }
            sleep(millis(5000))
          }
        }
"""+(NEVER if way!='stop' else '')+g.src(outer,4)+"\n"+at_+"\n"+g.src(fin,4)+"""
        printLine("ran on")
        Empty
      }
      f.start { ->
        for i in 1..5000 { if not begun.use() { sleep(millis(1)) } }
        7
      }
    }
    over.update { x -> True }
  }
"""
    g.slow=False
src=PRE+(MORE if more else '')+'fn body(a: Ref[Int]) -> () {\n  on Trap { t -> printLine("out") }\n  on F { s -> printLine("h0 {s.n}") }\n'+g.src(body,1)+'\n}\n'+'\n'.join(g.f)+'fn main() {\n  ref a = 0\n  body(a)\n'+(cs if can else '')+'  printLine("end {a.use()}")\n}\n'
m=M(); m.H=[(0,0,0,False)]
try: m.run(body,0)
except Trap:
    m.undo(0)
    m.out.append('out')
if can: m.out+=can; m.a+=ca
want=m.out+[f'end {m.a}']
os.makedirs(d,exist_ok=True); open(d+'/app.crag','w').write(src); open(d+'/want','w').write('\n'.join(want)+'\n')
open(d+'/package.crag','w').write('package demo 0.1\nruntime 0.0\nmain demo.app\n')
bad=0
for q in range(4):
    e=dict(os.environ); e.pop('CRAG_OPT',0); e.pop('CRAG_TORTURE',0)
    if q&1: e['CRAG_OPT']='1'
    if q&2: e['CRAG_TORTURE']='1'
    # No conflict while an attempt spins: `emit retry` is rightly not heard, the task runs on. That tells
    # nothing, so it runs again, spinning twice as long. If it never conflicts, that is reported.
    for spin in (300,600,1200,2400,4800,9600):
        open(d+'/app.crag','w').write(src.replace('spins(300 ',f'spins({spin} '))
        try: p=subprocess.run([bin_,'run'],cwd=d,env=e,capture_output=True,text=True,timeout=60)
        except subprocess.TimeoutExpired: p=None; break
        L=p.stdout.splitlines()
        if not(can and way=='retry' and p.returncode==0 and 'ran on' in L): break
        print(f'{seed} mode {q}: no conflict with spin {spin}',file=sys.stderr)
    if p is None: print(f'##### {seed} mode {q} HANG'); bad=1; continue
    if p.returncode or L!=want:
        i=next((i for i,(a,b) in enumerate(zip(L,want)) if a!=b),min(len(L),len(want)))
        print(f'##### {seed} mode {q} st {p.returncode} line {i}: got {L[max(0,i-1):i+4]} want {want[max(0,i-1):i+4]} {p.stderr[:300] if p.returncode else ""}'); bad=1
if not bad: shutil.rmtree(d); print('ok',way if can else '-')
