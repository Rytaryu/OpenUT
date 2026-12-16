"""pose-compare CSV: the same physical tracker exposed by two drivers (VIVE Hub = "other", and OpenUT).

1. Fits p_other = s * Ry(yaw) * p_openut + t (+ R(q_other) * d): a similarity between the two spaces, with and
   without a fixed offset d in the body frame of the other driver's device; split-half check; relative orientation.
2. Time lag of OpenUT behind the other driver, for the position and for the orientation, without prediction
   and at the display time.

usage: pc_pair.py CSV OTHER_DEV OPENUT_DEV [CSV OTHER_DEV OPENUT_DEV ...]"""
import os, sys, numpy as np
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pc_pred import load, qmul, qconj, qangle
from scipy.optimize import least_squares
def rot(q, v):
    qv = np.concatenate([np.zeros((len(q), 1)), np.broadcast_to(v, (len(q), 3))], 1)
    return qmul(qmul(q, qv), qconj(q))[:, 1:]
def Ry(th):
    c, s = np.cos(th), np.sin(th); return np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])
def prep(f, da, db, lag_ms=0.0):
    d = load(f); a = d[da]; b = d[db]
    n = min(len(a), len(b)); a, b = a[:n], b[:n]
    t = a[:,0]
    # shift OpenUT by lag (ms): compare hub(t) with openut(t+lag)
    k = int(round(lag_ms/2.0))
    if k>0: a, b = a[:-k], b[k:]
    elif k<0: a, b = a[-k:], b[:k]
    ok = (a[:, 22] == 200) & (b[:, 22] == 200)
    a, b = a[ok][::5], b[ok][::5]
    return a[:, 2:5], a[:, 5:9], b[:, 2:5], b[:, 5:9]
def fit(pa, qa, pb, use_d, x0=None):
    def res(x):
        pred = x[1] * pb @ Ry(x[0]).T + x[2:5]
        if use_d: pred = pred + rot(qa, x[5:8])
        return (pred - pa).ravel()
    x0 = np.array([0, 1, 0, 0, 0] + ([0, 0, 0] if use_d else []), float) if x0 is None else x0
    r = least_squares(res, x0)
    return r.x, res
def rms(x): return float(np.sqrt((np.linalg.norm(x.reshape(-1,3),axis=1)**2).mean())*1e3)

A = sys.argv[1:]
PAIRS = [(A[i], int(A[i + 1]), int(A[i + 2])) for i in range(0, len(A), 3)]
for f, da, db in PAIRS:
    best=None
    for lag in (-8,-4,0,4,8,12):
        pa, qa, pb, qb = prep(f, da, db, lag)
        x, res = fit(pa, qa, pb, True)
        e = rms(res(x))
        if best is None or e < best[0]: best=(e, lag, x, pa, qa, pb, qb)
    e, lag, x, pa, qa, pb, qb = best
    x0, res0 = fit(pa, qa, pb, False)
    # how much the tracker turned
    ang = qangle(qa, np.broadcast_to(qa[0], qa.shape))
    print(f"\n{os.path.basename(f)[11:19]} dev {da}/{db}: n {len(pa)}, orientation range p95 {np.percentile(ang,95):.0f} deg, best lag {lag} ms")
    print(f"  without offset: yaw {np.degrees(x0[0]):+.2f} scale {x0[1]:.4f} rms {rms(res0(x0)):.1f} mm")
    print(f"  with offset   : yaw {np.degrees(x[0]):+.2f} scale {x[1]:.4f} rms {e:.1f} mm, d (hub body frame) {np.round(x[5:8]*1e3,1)} |d| {np.linalg.norm(x[5:8])*1e3:.1f} mm")
    # split-half: fit on one half, test on the other
    h = len(pa)//2
    for tr, te, nm in ((slice(0,h), slice(h,None), 'fit 1st half, test 2nd'), (slice(h,None), slice(0,h), 'fit 2nd half, test 1st')):
        xa, _ = fit(pa[tr], qa[tr], pb[tr], True); xb, _ = fit(pa[tr], qa[tr], pb[tr], False)
        pred_d = xa[1]*pb[te]@Ry(xa[0]).T + xa[2:5] + rot(qa[te], xa[5:8]); pred_0 = xb[1]*pb[te]@Ry(xb[0]).T + xb[2:5]
        print(f"  {nm}: test rms without {rms(pred_0-pa[te]):.1f} mm, with {rms(pred_d-pa[te]):.1f} mm, d {np.round(xa[5:8]*1e3,1)}")
    # relative orientation after removing the yaw between the spaces
    yawq = np.array([np.cos(x[0]/2), 0, np.sin(x[0]/2), 0])
    rel = qmul(qconj(qa), qmul(np.broadcast_to(yawq, qb.shape), qb)); rel *= np.sign(rel[:, 1:2])
    m = rel.mean(0); m /= np.linalg.norm(m)
    sp = qangle(rel, np.broadcast_to(m, rel.shape))
    print(f"  hub^-1 * (yaw * openut): mean quat wxyz {np.round(m,4)} -> {np.degrees(2*np.arccos(abs(m[0]))):.1f} deg about {np.round(m[1:]/np.linalg.norm(m[1:]),3)}; spread rms {np.sqrt((sp**2).mean()):.2f} deg")

def prep_cols(f, da, db, lag_ms, cols):
    d = load(f); a = d[da]; b = d[db]; n = min(len(a), len(b)); a, b = a[:n], b[:n]
    k = int(round(lag_ms/2.0))
    if k>0: a, b = a[:-k], b[k:]
    elif k<0: a, b = a[-k:], b[:k]
    ok = (a[:, 22] == 200) & (b[:, 22] == 200)
    a, b = a[ok][::5], b[ok][::5]
    c = cols
    # the offset d is rotated by the orientation that belongs to the same read as the position:
    # q0 (columns 5:9) with the no-prediction position, qh (columns 12:16) with the display-time position
    q = slice(5, 9) if c == 2 else slice(12, 16)
    return a[:, c:c+3], a[:, q], b[:, c:c+3]
for f, da, db in PAIRS:
    for nm, c in (('no prediction (p0)',2),('display time (ph)',9)):
        out=[]
        for lag in range(-10,31,2):
            pa, qa, pb = prep_cols(f, da, db, lag, c)
            x, res = fit(pa, qa, pb, True); out.append((lag, rms(res(x)), x))
        b=min(out,key=lambda o:o[1]); z=[o for o in out if o[0]==0][0]
        print(f"{os.path.basename(f)[11:19]} dev {da}/{db} position, {nm}: rms at lag 0 {z[1]:.1f} mm; best lag {b[0]} ms rms {b[1]:.1f} mm; d {np.round(b[2][5:8]*1e3,1)}")

for f, da, db in PAIRS:
    d = load(f); a = d[da]; b = d[db]; n=min(len(a),len(b)); a,b=a[:n],b[:n]
    ok=(a[:,22]==200)&(b[:,22]==200)
    qa0,qb0=a[:,5:9],b[:,5:9]; qah,qbh=a[:,12:16],b[:,12:16]
    # angular speed of the hub pose
    k=4; w=np.zeros(n); w[k:-k]=np.radians(qangle(qa0[2*k:],qa0[:-2*k]))/(2*k*0.002)
    for name,(qa,qb) in (('no prediction (q0)',(qa0,qb0)),('at display time (qh)',(qah,qbh))):
        out=[]
        for lag in range(-15,16):   # samples of 2 ms; positive: OpenUT sample taken later
            if lag>=0: A,B,m=qa[:n-lag],qb[lag:],(ok[:n-lag]&ok[lag:]&(w[:n-lag]>1.0))
            else: A,B,m=qa[-lag:],qb[:n+lag],(ok[-lag:]&ok[:n+lag]&(w[-lag:]>1.0))
            rel=qmul(qconj(A[m]),B[m]); rel*=np.sign(rel[:,1:2]); mq=rel.mean(0); mq/=np.linalg.norm(mq)
            sp=qangle(rel,np.broadcast_to(mq,rel.shape)); out.append((lag*2,float(np.sqrt((sp**2).mean())),int(m.sum())))
        best=min(out,key=lambda x:x[1]); zero=[o for o in out if o[0]==0][0]
        print(f"{os.path.basename(f)[11:19]} dev {da}/{db} orientation, {name}: turning samples {zero[2]}, spread at lag 0: {zero[1]:.2f} deg; best lag {best[0]} ms (OpenUT later than hub by this) spread {best[1]:.2f} deg")
