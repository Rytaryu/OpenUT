"""Decode one dongle session file with `openut-dongle decode` and keep the pose reports as arrays.

usage: dongle_conv.py OPENUT_DONGLE_BINARY SESSION.jsonl.gz OUT.npz
Columns per tracker: mono_us, wall_ms, status, sequence, position 3, rotation wxyz, velocity 3, angular velocity 3."""
import sys, json, subprocess, numpy as np, os
D=sys.argv[1]; src=sys.argv[2]; out=sys.argv[3]
rows={'A':[], 'B':[], 'C':[]}
p=subprocess.Popen([D,'decode',src],stdout=subprocess.PIPE)
for l in p.stdout:
    if b'"type":"pose"' not in l: continue
    d=json.loads(l)
    r=rows.get(d['tracker'])
    if r is None: continue
    r.append([d['mono_us'], d['wall_ms'], d['tracking_status'], d['sequence']]+d['position_m']+d['rotation_wxyz']+d['velocity_m_s']+d['angular_velocity_rad_s'])
p.wait()
np.savez_compressed(out, **{k:np.array(v,dtype=np.float64) for k,v in rows.items() if v})
print(os.path.basename(src), {k:len(v) for k,v in rows.items()})
