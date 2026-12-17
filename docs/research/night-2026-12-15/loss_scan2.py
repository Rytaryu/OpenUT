#!/usr/bin/env python3
# Second pass: for each loss episode (status != 2, started from tracking and ended by recovery), compare the
# recovery position with the frozen position and with positions shortly before the loss; speed before the loss;
# settling after recovery. Also dump how the unknown bytes behave. Prints numbers only (no absolute positions).
import sys, os, gzip, json, struct, math, glob, pickle, collections
sess=sys.argv[1]; out=sys.argv[2]
names={}
tn=json.load(open(os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(sess))),'tracker-names.json')))
for r in tn['rows']: names[r['id']]='T%d'%r['number']
ST={}; res=collections.defaultdict(list); unk=collections.defaultdict(list)
for f in sorted(glob.glob(os.path.join(sess,'*.jsonl*'))):
    op=gzip.open if f.endswith('.gz') else open
    with op(f,'rt',errors='replace') as fh:
        for line in fh:
            if '"in"' not in line[:14]: continue
            i=line.find('"hex":"28')
            if i<0: continue
            h=line[i+7:line.find('"',i+7)]
            if h[18:22]!='1001': continue
            b=bytes.fromhex(h); ln=b[11]
            if ln<37: continue
            p=b[12:12+ln]
            j=line.find('"mono_us":'); t=int(line[j+10:line.find(',',j)])/1e6
            j=line.find('"wall_ms":'); wall=int(line[j+10:line.find(',',j)])
            name=names.get(b[4:9].hex(),'?')
            pos=struct.unpack_from('<3f',p,2); vel=struct.unpack_from('<3e',p,22)
            sb=p[36]; s=-1 if sb==0xff else sb&15
            S=ST.get(name)
            if S is None: S=ST[name]=dict(buf=collections.deque(maxlen=400),ep=None,post=[],prevt=None,k=0)
            S['k']+=1
            if S['k']%2000<3 or (s!=2 and S['k']%500<2):
                if len(unk[(name,s)])<12: unk[(name,s)].append((p[0],p[34:36].hex(),p[37:39].hex(),b[12+ln:].hex()))
            gap=S['prevt'] is not None and t-S['prevt']>1.0
            S['prevt']=t
            # settle tracking for finished episodes
            for e in S['post']:
                dtp=t-e['trec']
                if s==2 and dtp<=5.0:
                    d=math.dist(pos,e['prec'])
                    for key,lim in (('s05',0.5),('s2',2.0),('s5',5.0)):
                        if dtp<=lim: e[key]=max(e.get(key,0.0),d)
                elif s!=2: e['relost']=min(e.get('relost',9e9),dtp)
            S['post']=[e for e in S['post'] if t-e['trec']<=5.0]
            if gap:
                S['ep']=None; S['buf'].clear()
            if s==2:
                ep=S['ep']
                if ep is not None:
                    ep['dur']=t-ep['t0']; ep['trec']=t; ep['prec']=pos
                    ep['disp']=math.dist(pos,ep['frozen'])
                    for key,pp in ep['before'].items(): ep['d_'+key]=math.dist(pos,pp)
                    ep['dh']=abs(pos[1]-ep['frozen'][1])
                    e2={k:v for k,v in ep.items() if k not in('before',)}
                    res[name].append(e2); S['post'].append(e2); S['ep']=None
                S['buf'].append((t,pos,vel))
            else:
                if S['ep'] is None and len(S['buf'])>50:
                    buf=S['buf']; t0=buf[-1][0]; fr=buf[-1][1]
                    before={}
                    for key,back in (('b025',0.25),('b05',0.5),('b1',1.0),('b2',2.0)):
                        c=[x for x in buf if x[0]<=t0-back]
                        if c: before[key]=c[-1][1]
                    sp=[math.sqrt(sum(v*v for v in x[2])) for x in buf if x[0]>=t0-1.0 and all(v==v for v in x[2])]
                    # path length in last 1s and distance frozen<-1s before
                    S['ep']=dict(start=wall,t0=t,frozen=fr,before=before,vmax1=max(sp) if sp else float('nan'),
                                 vend=sp[-1] if sp else float('nan'),st0=s)
                    S['buf']=collections.deque(maxlen=400)
pickle.dump(dict(res=dict(res),unk=dict(unk)),open(out,'wb'))
import time
for name in sorted(res):
    print('==',name)
    for e in res[name]:
        if e['dur']<0.5: continue
        print('  %s dur %6.1fs vmax1s %5.2f vend %5.2f | recovery vs frozen %.2f m (height %.2f) | vs -0.25s %s -0.5s %s -1s %s -2s %s | settle 0.5s %.2f 2s %.2f 5s %.2f relost %s'%(
          time.strftime('%H:%M:%S',time.gmtime(e['start']/1000)),e['dur'],e['vmax1'],e['vend'],e['disp'],e['dh'],
          *['%.2f'%e['d_'+k] if 'd_'+k in e else '-' for k in ('b025','b05','b1','b2')],e.get('s05',0),e.get('s2',0),e.get('s5',0),'%.1f'%e['relost'] if 'relost' in e else '-'))
print('unknown bytes (idx0, b34-35, b37-38, tail):')
for k in sorted(unk): print(' ',k,unk[k][:8])
