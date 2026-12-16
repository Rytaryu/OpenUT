"""pose-compare CSV, per device: (1) whether the angular velocity SteamVR returns matches the world-frame or the
body-frame rate of the returned orientation; (2) how uneven the displayed pose advances from frame to frame
(the pose predicted to the display time, taken once per frame at 72, 90 and 120 Hz).

usage: pc_dev.py CSV..."""
import os, sys, numpy as np
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pc_pred import load, qmul, qconj, qangle
def qlog(q):
    q = q * np.sign(q[:, :1]); v = q[:, 1:]; n = np.linalg.norm(v, axis=1); a = 2*np.arctan2(n, q[:, 0])
    return v * (a/np.maximum(n,1e-12))[:, None]
def rot(q, v):
    qv = np.concatenate([np.zeros((len(v), 1)), v], 1); return qmul(qmul(q, qv), qconj(q))[:, 1:]
for f in sys.argv[1:]:
    d = load(f); f = os.path.basename(f)
    for dev, a in sorted(d.items()):
        t, q0, w = a[:,0], a[:,5:9], a[:,19:22]; ok = a[:,22]==200
        if np.mean(np.linalg.norm(w,axis=1)>1e-6) < 0.5: print(f"{f[11:19]} dev {dev}: no angular velocity reported"); continue
        k=5; dt=(t[2*k:]-t[:-2*k])
        ww = qlog(qmul(q0[2*k:], qconj(q0[:-2*k])))/dt[:,None]      # world-frame rate
        wb = qlog(qmul(qconj(q0[:-2*k]), q0[2*k:]))/dt[:,None]      # body-frame rate
        wr = w[k:-k]; m = ok[k:-k] & (np.linalg.norm(ww,axis=1)>1.0) & (np.linalg.norm(ww,axis=1)<15)
        if m.sum()<200: print(f"{f[11:19]} dev {dev}: turning samples {m.sum()}"); continue
        def cmp(ref):
            c = [np.corrcoef(wr[m,i], ref[m,i])[0,1] for i in range(3)]
            ang = np.degrees(np.arccos(np.clip((wr[m]*ref[m]).sum(1)/np.linalg.norm(wr[m],axis=1)/np.linalg.norm(ref[m],axis=1),-1,1)))
            return f"corr {c[0]:+.2f} {c[1]:+.2f} {c[2]:+.2f}, direction diff median {np.median(ang):5.1f} deg"
        # tilt of the device from identity
        tilt = np.degrees(2*np.arccos(np.clip(np.abs(q0[k:-k][m][:,0]),0,1)))
        print(f"{f[11:19]} dev {dev}: n {m.sum()}, device tilt median {np.median(tilt):.0f} deg | returned w vs world rate: {cmp(ww)} | vs body rate: {cmp(wb)}")

for f in sys.argv[1:]:
    d = load(f); f = os.path.basename(f)
    for dev in sorted(d):
        a = d[dev]; t = a[:,0]; ok = a[:,22]==200
        out=[]
        for fps in (72, 90, 120):
            # take the displayed pose once per frame
            tf = np.arange(t[0], t[-1], 1.0/fps); i = np.searchsorted(t, tf).clip(0, len(t)-1)
            q = a[i,12:16]; p = a[i,9:12]; o = ok[i]
            dq = np.radians(qangle(q[1:], q[:-1])); dp = np.linalg.norm(np.diff(p,axis=0),axis=1)
            # second difference = change of the per-frame step: what looks like judder
            j_r = np.abs(np.diff(dq)); j_p = np.abs(np.diff(dp))
            w = dq[:-1]*fps; v = dp[:-1]*fps; m = o[2:] & o[1:-1] & o[:-2]
            tr = m & (w>1) & (w<6); mv = m & (v>0.3) & (v<3)
            out.append(f"{fps} fps: rot step change rms {np.degrees(np.sqrt((j_r[tr]**2).mean())):.3f} deg (mean step {np.degrees(dq[:-1][tr].mean()):.2f}), pos step change rms {np.sqrt((j_p[mv]**2).mean())*1e3:.2f} mm (mean step {dp[:-1][mv].mean()*1e3:.1f})")
        print(f"{f[11:19]} dev {dev}:\n   " + "\n   ".join(out))
