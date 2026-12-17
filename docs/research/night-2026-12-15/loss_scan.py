#!/usr/bin/env python3
# Scan an OpenUT dongle recording (sessions/<stamp>) and summarize what arrives during tracking loss.
# Reads only. Prints aggregate numbers; no positions or identifiers are printed (trackers are labeled by
# the number in tracker-names.json).
import sys, os, gzip, json, struct, math, glob, pickle, collections
sess = sys.argv[1]; out = sys.argv[2]
names = {}
try:
    tn = json.load(open(os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(sess))), 'tracker-names.json')))
    for r in tn['rows']: names[r['id']] = 'T%d' % r['number']
except Exception as e: print('names:', e)
def qmul(a,b):
    aw,ax,ay,az=a; bw,bx,by,bz=b
    return (aw*bw-ax*bx-ay*by-az*bz, aw*bx+ax*bw+ay*bz-az*by, aw*by-ax*bz+ay*bw+az*bx, aw*bz+ax*by-ay*bx+az*bw)
def qconj(a): return (a[0],-a[1],-a[2],-a[3])
def qang(q):
    w=min(1.0,abs(q[0])); return 2*math.degrees(math.acos(w))
def qnorm(q):
    n=math.sqrt(sum(x*x for x in q)) or 1.0; return tuple(x/n for x in q)
def twist_deg(q,axis):  # rotation about world axis index (1=x,2=y,3=z) contained in q
    w=q[0]; v=q[axis]; n=math.hypot(w,v)
    if n<1e-9: return 180.0
    return 2*math.degrees(math.atan2(abs(v),abs(w)))
def close_episode(ep,ended,cur):
    # cur is the tracking report that ends the episode (None when a gap ends it).
    rec=dict(start=ep['start'],dur=ep['tend']-ep['t0'],n=ep['n'],sc=dict(ep['sc']),path=ep['path'],avint=ep['avint'],
             avmean=ep['avsum']/max(1,ep['n']),avmax=ep['avmax'],npos=len(ep['pos_set']),zero=ep['zero'],velnz=ep['velnz'],
             maxdev=ep['maxdev'],ended=ended)
    rec['netrot']=qang(qmul(qconj(ep['q0']),ep['qend']))
    rec['from_tracking']=ep['last_tr'] is not None   # a tracking report preceded the episode in the same segment
    if cur is not None:
        q=cur['q']; t=cur['t']
        lc=ep['lastcur']; j=qmul(q,qconj(lc['q']))  # world-frame orientation step at recovery (last lost report -> first tracking report)
        rec['jump']=qang(j); rec['jdt']=t-lc['t']; rec['jav']=math.degrees(lc['avn'])*(t-lc['t']) if lc['avn']==lc['avn'] else float('nan')
        rec['jtw']=tuple(twist_deg(j,i) for i in (1,2,3))
    if ep['last_tr'] is not None and cur is not None:
        pos=cur['pos']
        rec['disp']=math.dist(ep['last_tr']['pos'],pos)
        rec['dispv']=tuple(pos[i]-ep['last_tr']['pos'][i] for i in range(3))
        pre=ep['pre']  # entry step too: last tracked -> first lost
        if pre is not None: rec['ejump']=qang(qmul(ep['q0'],qconj(pre['q'])))
    return rec
st = {}   # per tracker state
eps = collections.defaultdict(list)
strings = collections.Counter(); kinds=collections.Counter(); lens=collections.Counter()
tail = collections.defaultdict(collections.Counter)
series = collections.defaultdict(list)  # per tracker coarse series for later use: (wall_ms, status)
n=0
files = sorted(glob.glob(os.path.join(sess,'*.jsonl*')))
for f in files:
    op = gzip.open if f.endswith('.gz') else open
    with op(f,'rt',errors='replace') as fh:
        for line in fh:
            if '"in"' not in line[:14]: continue
            try: d=json.loads(line)
            except Exception: continue
            h=d['hex']
            if not h.startswith('28'): kinds['rep_'+h[:2]]+=1; continue
            b=bytes.fromhex(h)
            if len(b)<13: continue
            tid=b[4:9].hex(); kind=b[9]|(b[10]<<8); ln=b[11]; p=b[12:12+ln]
            kinds[hex(kind)]+=1
            if kind==0x0101:
                s=p.decode('ascii','replace').strip('\x00')
                key=s.split(':')[0][:6] if ':' in s else s[:4]
                strings[(names.get(tid,'?'),key)]+=1
                if s[:3].lower() in ('p83','p82') or s.startswith('P61'):
                    eps[('str',names.get(tid,'?'))].append((d['wall_ms'],s[:40]))
                continue
            if kind!=0x0110 or ln<37: continue
            lens[ln]+=1; n+=1
            t=d['mono_us']/1e6; wall=d['wall_ms']
            pos=struct.unpack_from('<3f',p,2); qx,qy,qz,qw=struct.unpack_from('<4e',p,14)
            vel=struct.unpack_from('<3e',p,22); av=struct.unpack_from('<3e',p,28)
            sb=p[36]; s=-1 if sb==0xff else sb&0x0f; flag=0 if sb==0xff else sb>>4
            q=qnorm((qw,qx,qy,qz))
            name=names.get(tid,tid[:2])
            S=st.get(name)
            if S is None:
                S=st[name]=dict(prev=None,ep=None,last_tr=None,cnt=collections.Counter(),flagc=collections.Counter(),gaps=0,first=wall,last=wall)
            S['cnt'][s]+=1; S['flagc'][(s,flag)]+=1; S['last']=wall
            tail[(name,'trk' if s==2 else 'lost')][(p[34:36].hex()=='0000', p[37:39].hex() if ln>=39 else '', b[12+ln:].hex()[-4:])]+=0  # placeholder
            pv=S['prev']
            gap = pv is not None and t-pv['t']>1.0
            avn=math.sqrt(sum(x*x for x in av)) if all(x==x for x in av) else float('nan')
            cur=dict(t=t,wall=wall,pos=pos,q=q,s=s,av=av,avn=avn,vel=vel)
            ep=S['ep']
            if gap:
                # A gap in the reports (more than 1 s) ends the segment. Close the open episode as 'gap' and
                # forget the tracking state from before the gap: an episode after the gap counts as "started
                # from tracking" only if a tracking report arrives in the same segment.
                S['gaps']+=1
                if ep is not None:
                    eps[name].append(close_episode(ep,'gap',None)); S['ep']=None; ep=None
                S['last_tr']=None; pv=None
            if s!=2:
                if ep is None:
                    ep=S['ep']=dict(start=wall,t0=t,n=0,sc=collections.Counter(),path=0.0,avsum=0.0,avmax=0.0,avint=0.0,pos_set=set(),zero=0,
                                    last_tr=S['last_tr'],q0=q,velnz=0,maxdev=0.0,qpath=[],pre=pv)
                ep['n']+=1; ep['sc'][s]+=1
                if pv is not None and pv['s']!=2 or (pv is not None and ep['n']>1):
                    dq=qmul(qconj(pv['q']),q); a=qang(dq); ep['path']+=a
                    dt=t-pv['t']
                    if avn==avn: ep['avint']+=math.degrees(avn)*dt
                if avn==avn: ep['avsum']+=avn; ep['avmax']=max(ep['avmax'],avn)
                if len(ep['pos_set'])<50: ep['pos_set'].add(pos)
                if pos==(0.0,0.0,0.0): ep['zero']+=1
                if any(v!=0 for v in vel): ep['velnz']+=1
                if ep['last_tr'] is not None:
                    lp=ep['last_tr']['pos']; dv=math.dist(lp,pos)
                    if pos!=(0.0,0.0,0.0): ep['maxdev']=max(ep['maxdev'],dv)
                ep['qend']=q; ep['tend']=t; ep['lastcur']=cur
            else:
                if ep is not None:
                    eps[name].append(close_episode(ep,'recovered',cur)); S['ep']=None
                S['last_tr']=cur
            S['prev']=cur
pickle.dump(dict(eps=dict(eps),st={k:dict(cnt=dict(v['cnt']),flagc=dict(v['flagc']),gaps=v['gaps'],first=v['first'],last=v['last']) for k,v in st.items()},strings=dict(strings),kinds=dict(kinds),lens=dict(lens)),open(out,'wb'))
print('poses',n,'files',len(files),'kinds',dict(kinds),'lens',dict(lens))
for k,v in sorted(st.items()):
    tot=sum(v['cnt'].values()); print(k,'samples',tot,'hours',round((v['last']-v['first'])/3.6e6,2),'status',dict(v['cnt']),'gaps>1s',v['gaps'],'flag',{str(a):b for a,b in sorted(v['flagc'].items())})
