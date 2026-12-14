"""Synthetic pose-compare CSV to check pc_pair.py: one tracker seen as two devices (5 = other, 10 = openut),
both predicted without error to the display time (18 ms), with a body-frame origin offset d on device 5 and
a yaw, scale and shift between the two spaces.  Position and orientation change together.
usage: synth_pair.py OUT.csv      then: pc_pair.py OUT.csv 5 10
Expected: 'display time (ph)' best lag 0 ms, rms ~0 mm, d = (-17, -10, -15.5) mm."""
import sys
import numpy as np

H = 0.018
D = np.array([-0.017, -0.010, -0.0155])
YAW, SCALE, SHIFT = -0.017, 1.004, np.array([0.3, -0.1, 0.2])


def quat(t):
    ax = np.stack([np.sin(0.9 * t), np.cos(1.3 * t), np.sin(0.5 * t + 1)], 1)
    ax /= np.linalg.norm(ax, axis=1)[:, None]
    ang = 1.2 * np.sin(2.1 * t) + 0.8 * np.sin(3.3 * t + 0.4)
    return np.concatenate([np.cos(ang / 2)[:, None], ax * np.sin(ang / 2)[:, None]], 1)


def rot(q, v):
    w, u = q[:, :1], q[:, 1:]
    v = np.broadcast_to(v, u.shape)
    return v + 2 * np.cross(u, np.cross(u, v) + w * v)


def centre(t):
    return np.stack([0.3 * np.sin(1.7 * t), 1.0 + 0.2 * np.sin(2.3 * t + 1), 0.25 * np.cos(1.1 * t)], 1)


def ry(th):
    c, s = np.cos(th), np.sin(th)
    return np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])


def poses(t):
    q, c = quat(t), centre(t)
    p_other = c + rot(q, D)                       # device 5: origin shifted by d in its body frame
    p_open = (c - SHIFT) @ ry(YAW) / SCALE        # device 10: p_other - R d = s Ry(yaw) p_open + shift
    return p_other, q, p_open, q


t = np.arange(0, 20, 0.002)
p5, q5, p10, q10 = poses(t)
p5h, q5h, p10h, q10h = poses(t + H)
with open(sys.argv[1], "w") as f:
    f.write("t_us,frame,h_ms,device,driver,name_number,connected,valid,result,p0_x,p0_y,p0_z,q0_w,q0_x,q0_y,q0_z,"
            "ph_x,ph_y,ph_z,qh_w,qh_x,qh_y,qh_z,v_x,v_y,v_z,w_x,w_y,w_z\n")
    for i in range(len(t)):
        for dev, drv, p, q, ph, qh in ((5, "other", p5, q5, p5h, q5h), (10, "openut", p10, q10, p10h, q10h)):
            vals = list(p[i]) + list(q[i]) + list(ph[i]) + list(qh[i]) + [0] * 6
            f.write(f"{int(t[i] * 1e6)},{i},{H * 1e3},{dev},{drv},,1,1,200," + ",".join(repr(float(x)) for x in vals) + "\n")
