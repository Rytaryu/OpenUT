#!/usr/bin/env python3
# Self-test for loss_scan.py, loss_scan2.py and loss_table.py with synthetic recordings (no real data).
# usage: python3 selftest.py   (run in this folder; writes only to a temporary folder)
import json, os, struct, subprocess, sys, tempfile, pickle
HERE = os.path.dirname(os.path.abspath(__file__))
TID = bytes.fromhex('0102030405')

def report(mono_ms, status, pos=(0.0, 1.0, 0.0), vel=(0.0, 0.0, 0.0)):
    p = bytearray(37)
    struct.pack_into('<3f', p, 2, *pos)
    struct.pack_into('<4e', p, 14, 0.0, 0.0, 0.0, 1.0)
    struct.pack_into('<3e', p, 22, *vel)
    p[36] = status
    b = bytes([0x28, 0, 0, 0]) + TID + bytes([0x10, 0x01, len(p)]) + bytes(p)
    return json.dumps({'type': 'in', 'mono_us': mono_ms * 1000, 'wall_ms': 1_700_000_000_000 + mono_ms, 'hex': b.hex()}, separators=(',', ':'))

def run(lines):
    root = tempfile.mkdtemp()
    sess = os.path.join(root, 'dongle', 'sessions', 's1'); os.makedirs(sess)
    json.dump({'rows': [{'id': TID.hex(), 'number': 1}]}, open(os.path.join(root, 'tracker-names.json'), 'w'))
    open(os.path.join(sess, 's1-001.jsonl'), 'w').write('\n'.join(lines) + '\n')
    n, m = os.path.join(root, 'n.pkl'), os.path.join(root, 'm.pkl')
    subprocess.run([sys.executable, os.path.join(HERE, 'loss_scan.py'), sess, n], check=True, stdout=subprocess.DEVNULL)
    subprocess.run([sys.executable, os.path.join(HERE, 'loss_scan2.py'), sess, m], check=True, stdout=subprocess.DEVNULL)
    out = subprocess.run([sys.executable, os.path.join(HERE, 'loss_table.py'), 'x:%s:%s' % (n, m)], check=True,
                         capture_output=True, text=True).stdout
    return pickle.load(open(n, 'rb')), pickle.load(open(m, 'rb')), out

def tracked(t0, t1, speed):
    return [report(t, 2, pos=(speed * (t - t0) / 1000.0, 1.0, 0.0), vel=(speed, 0.0, 0.0)) for t in range(t0, t1, 8)]

# 1. Two losses whose start times round to neighbouring seconds must not exchange their speeds.
#    Loss A starts at 1,000 ms after slow tracking (0.2 m/s), loss B at 2,432 ms after fast tracking (2.0 m/s).
L = tracked(0, 1000, 0.2) + [report(t, 4) for t in range(1000, 2024, 8)]          # A: 1.016 s
L += tracked(2024, 2432, 2.0) + [report(t, 4) for t in range(2432, 3456, 8)]      # B: 1.016 s
L += tracked(3456, 4000, 0.0)
n, m, out = run(L)
starts = sorted(e['start'] - 1_700_000_000_000 for e in n['eps']['T1'])
assert starts == [1000, 2432], starts
assert 'joined with the second scan 2 duplicate start times in the second scan 0' in out, out
assert 'before the loss <=0.3 m/s: n 1 ' in out and 'before the loss >1 m/s: n 1 ' in out, out

# 2. A loss after a gap in the reports must not count as "started from tracking" unless a tracking report
#    arrived after the gap.
L = tracked(0, 1000, 0.0)                                   # tracking, then 1.984 s without reports
L += [report(t, 4) for t in range(2984, 4000, 8)]           # only status 4 after the gap (1.008 s)
L += tracked(4000, 4400, 0.0)
n, m, out = run(L)
(e,) = n['eps']['T1']
assert e['ended'] == 'recovered' and not e['from_tracking'] and 'disp' not in e, e
assert 'that started from tracking and ended by recovery: 0 ' in out, out

# 3. A loss cut by a gap is closed as 'gap' and the loss after it starts a new episode.
L = tracked(0, 1000, 0.0) + [report(t, 4) for t in range(1000, 2000, 8)]
L += [report(t, 4) for t in range(4000, 5000, 8)] + tracked(5000, 5400, 0.0)
n, m, out = run(L)
assert [e['ended'] for e in n['eps']['T1']] == ['gap', 'recovered'], n['eps']['T1']
assert [e['from_tracking'] for e in n['eps']['T1']] == [True, False]
print('ok')
