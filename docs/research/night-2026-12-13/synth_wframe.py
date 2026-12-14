"""Synthetic pose-compare CSV to check pc_wframe.py: one OpenUT device turning in varied directions,
predicted to the display time (18 ms) with the true world-frame angular velocity applied either on the
world side (qH = exp(w H) q0) or on the device side (qH = q0 exp(b H), b = Ry(-psi) w), psi = 37 deg.
usage: synth_wframe.py world|device OUT.csv     then: pc_wframe.py OUT.csv
Expected verdicts: WORLD frame for 'world', DEVICE frame for 'device' (E_B at psi 37)."""
import sys
import numpy as np

H, PSI = 0.018, np.radians(37.0)


def qmul(a, b):
    w1, x1, y1, z1 = a.T; w2, x2, y2, z2 = b.T
    return np.stack([w1*w2-x1*x2-y1*y2-z1*z2, w1*x2+x1*w2+y1*z2-z1*y2,
                     w1*y2-x1*z2+y1*w2+z1*x2, w1*z2+x1*y2-y1*x2+z1*w2], 1)


def qexp(v):
    a = np.linalg.norm(v, axis=1)
    s = np.where(a > 1e-12, np.sin(a / 2) / np.maximum(a, 1e-12), 0.5)
    return np.concatenate([np.cos(a / 2)[:, None], v * s[:, None]], 1)


def ry(th):
    c, s = np.cos(th), np.sin(th)
    return np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])


dt = 0.002
t = np.arange(0, 20, dt)
w = np.stack([4 * np.sin(2 * np.pi * 1.0 * t), 3 * np.sin(2 * np.pi * 0.7 * t + 1), 3.5 * np.sin(2 * np.pi * 1.3 * t + 2)], 1)
q = np.zeros((len(t), 4)); q[0] = [np.cos(0.5), np.sin(0.5), 0, 0]      # tilted start
for i in range(1, len(t)):
    q[i] = qmul(qexp(w[i - 1:i] * dt), q[i - 1:i])[0]                   # world-frame rate: left multiplication
if sys.argv[1] == "world":
    qh = qmul(qexp(w * H), q)
else:
    qh = qmul(q, qexp((w @ ry(-PSI).T) * H))
with open(sys.argv[2], "w") as f:
    f.write("t_us,frame,h_ms,device,driver,name_number,connected,valid,result,p0_x,p0_y,p0_z,q0_w,q0_x,q0_y,q0_z,"
            "ph_x,ph_y,ph_z,qh_w,qh_x,qh_y,qh_z,v_x,v_y,v_z,w_x,w_y,w_z\n")
    for i in range(len(t)):
        vals = [0, 1, 0] + list(q[i]) + [0, 1, 0] + list(qh[i]) + [0, 0, 0] + list(w[i])
        f.write(f"{int(t[i] * 1e6)},{i},{H * 1e3},5,openut,1,1,1,200," + ",".join(repr(float(x)) for x in vals) + "\n")
