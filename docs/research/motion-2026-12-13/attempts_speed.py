"""After-calibration error of the recorded attempts, binned by controller speed (with and without the
fitted time shift) and by the distance from the centre of the overlap interval.

usage: attempts_speed.py FOLDER_OF_ATTEMPTS   (uses calibx.py, exp1.py, exp3.py, exp9.py of ../calib-accel-2026-12-10)"""
import os, sys, numpy as np
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "calib-accel-2026-12-10"))
from calibx import *
import exp1, exp3

GAP = 0.05


def velocity(t, p, half=0.05):
    """Central-difference velocity over +-half seconds; NaN where the samples have a gap."""
    v = np.full_like(p, np.nan)
    for i in range(len(t)):
        a = np.searchsorted(t, t[i] - half, side="left")
        b = np.searchsorted(t, t[i] + half, side="right") - 1
        if b > a and t[b] - t[a] >= half and np.max(np.diff(t[a:b + 1])) <= GAP:
            v[i] = (p[b] - p[a]) / (t[b] - t[a])
    return v


paths=[p for p in exp3.load(sys.argv[1])]
rows=[]
for p in paths:
    att=Attempt(p)
    if not att.after: continue
    T=exp1.recorded_transform(att)
    try: iv=exp1.overlap_interval(att,T)
    except Exception: continue
    if iv[1]-iv[0] < 2: continue
    t,pc,phat,Rt=exp1.after_pairs(att,T)
    m=(t>=iv[0])&(t<iv[1]); t,pc,phat,Rt=t[m],pc[m],phat[m],Rt[m]
    g=exp1.fit_grip(pc,phat,Rt)
    r=pc-phat-np.einsum('nij,j->ni',Rt,g)
    v=velocity(t,pc)
    # same, but without the time shift of the tracker samples (what is shown before any prediction)
    T0=dict(T); T0['dp']=0
    t0,pc0,phat0,Rt0=exp1.after_pairs(att,T0)
    m0=(t0>=iv[0])&(t0<iv[1])
    r0=(pc0-phat0-np.einsum('nij,j->ni',Rt0,g))[m0]
    v0=velocity(t0[m0],pc0[m0])
    # centre of the calibration samples (controller side) and distance from it
    c=pc.mean(0)
    rows.append(dict(dp=T['dp'],r=r,v=v,r0=r0,v0=v0,dist=np.linalg.norm(pc-c,axis=1),g=np.linalg.norm(g)))
print('attempts',len(rows),'dp',[r['dp'] for r in rows])
print('grip offset |g| cm (controller origin from the tracker point, tracker body frame):',np.round([r['g']*100 for r in rows],1))
cat=lambda k: np.concatenate([r[k] for r in rows])
e=np.linalg.norm(cat('r'),axis=1); sp=np.linalg.norm(cat('v'),axis=1); dist=cat('dist')
e0=np.linalg.norm(cat('r0'),axis=1); sp0=np.linalg.norm(cat('v0'),axis=1)
def b(x,y,edges):
    return ' '.join(f"{np.median(y[(x>=lo)&(x<hi)])*1e3:5.1f}({((x>=lo)&(x<hi)).sum():4d})" if ((x>=lo)&(x<hi)).sum()>=5 else '   - ' for lo,hi in zip(edges[:-1],edges[1:]))
E=[0,0.1,0.3,0.6,1.0,np.inf]
print('median error mm by controller speed [0,.1) [.1,.3) [.3,.6) [.6,1) [1,inf):')
print('  with the time shift   :',b(sp,e,E))
print('  without the time shift:',b(sp0,e0,E))
print('median error mm by distance from the centre of the interval [0,.1) [.1,.2) [.2,.3) [.3,.5) m:',b(dist,e,[0,0.1,0.2,0.3,0.5]))
print('rms mm with / without the time shift:',np.sqrt((e**2).mean())*1e3,np.sqrt((e0**2).mean())*1e3)
