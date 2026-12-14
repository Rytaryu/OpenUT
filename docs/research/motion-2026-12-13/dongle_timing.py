"""Spread of the time at which pose reports were received (npz from dongle_conv.py) and what it does to an
extrapolated position (speed x timing deviation).  usage: dongle_timing.py NPZ..."""
import sys, glob, numpy as np
from scipy.signal import savgol_filter
res={k:[] for k in 'ABC'}
dts=[]; devs=[]; vj=[]
for p in sys.argv[1:]:
    z=np.load(p, allow_pickle=True)
    for tr in 'ABC':
        if tr not in z.files or len(z[tr])<2000: continue
        a_=z[tr]; g={'mono_us':a_[:,0],'status':a_[:,2].astype(int),'seq':a_[:,3],'pos':a_[:,4:7],'vel':a_[:,11:14]}
        t=g['mono_us'].astype(float)*1e-6; st=g['status']; ok=(st&0xf)==2
        dt=np.diff(t); dts.append(dt[(dt<0.1)])
        # deviation of the receipt time from a locally smooth clock (median filter over 0.4 s of the 8 ms grid)
        n=len(t); i=np.arange(n)
        # split at gaps
        cuts=np.flatnonzero(dt>0.05)+1
        for a,b in zip(np.r_[0,cuts], np.r_[cuts,n]):
            if b-a<300: continue
            tt=t[a:b]; sm=savgol_filter(tt,101,1); dev=(tt-sm)[50:-50]; devs.append(dev)
            # position consequence: apparent position error = speed * timing deviation
            pos=g['pos'][a:b]; v=np.linalg.norm(g['vel'][a:b],axis=1)[50:-50]; o=ok[a:b][50:-50]
            vj.append(np.stack([v[o], np.abs(dev[o])],1))
dts=np.concatenate(dts); devs=np.concatenate(devs); vj=np.concatenate(vj)
print('receipt interval ms: median %.2f, p5 %.2f, p95 %.2f, p99 %.2f; share <2 ms %.3f, share >14 ms %.3f'%(np.median(dts)*1e3,*np.percentile(dts,[5,95,99])*1e3,(dts<0.002).mean(),(dts>0.014).mean()))
print('receipt time deviation from a smooth clock ms: rms %.2f, p95 |dev| %.2f, p99 %.2f'%(np.sqrt((devs**2).mean())*1e3,*np.percentile(np.abs(devs),[95,99])*1e3))
for lo,hi in ((0.1,0.5),(0.5,1),(1,3)):
    m=(vj[:,0]>=lo)&(vj[:,0]<hi)
    print(f'  speed {lo}-{hi} m/s: n {m.sum()}, position consequence rms {np.sqrt(((vj[m,0]*vj[m,1])**2).mean())*1e3:.2f} mm')
