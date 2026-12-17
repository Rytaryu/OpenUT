#!/usr/bin/env python3
# Join the outputs of loss_scan.py and loss_scan2.py and print the aggregate numbers used in
# docs/research/findings-2026-12-15-night.md (section 3). usage: loss_table.py LABEL:scan.pkl:scan2.pkl ...
import pickle, statistics, collections, sys
rows = []; dup = 0; joined = 0
for arg in sys.argv[1:]:
    night, f, g = arg.split(':')
    d = pickle.load(open(f, 'rb')); m = pickle.load(open(g, 'rb'))
    for name in sorted(d['st']):
        s = d['st'][name]; c = s['cnt']; tot = sum(c.values())
        print(night, name, 'hours %.2f' % ((s['last'] - s['first']) / 3.6e6),
              'status share 2: %.2f%% 3: %.2f%% 4: %.2f%%' % tuple(100 * c.get(k, 0) / tot for k in (2, 3, 4)))
    for name, eps in d['eps'].items():
        if isinstance(name, tuple): continue
        # Both scans take an episode's start from the same report (its wall_ms), so join on the exact value.
        by_start = {}
        for e in m['res'].get(name, []):
            if e['start'] in by_start: dup += 1
            by_start[e['start']] = e
        for e in eps:
            mm = by_start.get(e['start'])
            if mm is not None: joined += 1
            rows.append(dict(night=night, name=name, kind=''.join(str(k) for k in sorted(e['sc'])), ended=e['ended'],
                             dur=e['dur'], from_tracking=e.get('from_tracking', False), jump=e.get('jump'), jtw=e.get('jtw'), disp=e.get('disp'), path=e['path'],
                             avint=e['avint'], zero=e['zero'], n=e['n'], npos=e['npos'],
                             vmax=mm['vmax1'] if mm else None, dh=mm.get('dh') if mm else None))
nan = float('nan')
def med(v): v = list(v); return statistics.median(v) if v else nan   # empty groups print nan
def mx(v): v = list(v); return max(v) if v else nan
def mn(v): v = list(v); return min(v) if v else nan
print('episodes', len(rows), 'joined with the second scan', joined, 'duplicate start times in the second scan', dup)
s4 = [r for r in rows if r['kind'] == '4']
print('status-4 runs', len(s4), 'reports', sum(r['n'] for r in s4), 'zero-position reports', sum(r['zero'] for r in s4),
      'runs with more than one position value', sum(r['npos'] > 1 for r in s4))
R = [r for r in s4 if r['ended'] == 'recovered' and r['from_tracking'] and r['dur'] >= 1]
print('status-4 runs of 1 s or longer that started from tracking and ended by recovery:', len(R),
      dict(collections.Counter(r['night'] for r in R)), dict(collections.Counter(r['name'] for r in R)))
print('report rate (median, Hz): %.0f' % med([r['n'] / r['dur'] for r in R]))
P = [r for r in R if r['path'] > 20]
print('integrated angular speed / orientation path (median over %d runs): %.3f' % (len(P), med([r['avint'] / r['path'] for r in P])))
print('orientation step at recovery (deg): median %.1f, <=3: %d, 3-8: %d, >8: %d' % (
    med([r['jump'] for r in R]), sum(r['jump'] <= 3 for r in R), sum(3 < r['jump'] <= 8 for r in R), sum(r['jump'] > 8 for r in R)))
print('  steps of 3 deg or more (total, about x, y, z):', [(round(r['jump'], 1),) + tuple(round(x, 1) for x in r['jtw']) for r in R if r['jump'] >= 3])
for lo, hi in ((1, 5), (5, 20), (20, 1e9)):
    S = [r for r in R if lo <= r['dur'] < hi]
    print('duration %g-%g s: n %d | orientation step median %.1f max %.1f | position step median %.2f max %.2f m | orientation path median %.0f deg' % (
        lo, hi, len(S), med([r['jump'] for r in S]), mx(r['jump'] for r in S), med([r['disp'] for r in S]), mx(r['disp'] for r in S), med([r['path'] for r in S])))
for lab, cond in (('<=0.3', lambda v: v <= 0.3), ('0.3-1', lambda v: 0.3 < v <= 1.0), ('>1', lambda v: v > 1.0)):
    S = [r for r in R if r['vmax'] is not None and cond(r['vmax'])]
    print('max speed in the last second before the loss %s m/s: n %d | duration median %.1f (%.1f-%.1f) s | position step median %.2f min %.2f max %.2f m | >0.3 m: %d, >1 m: %d' % (
        lab, len(S), med([r['dur'] for r in S]), mn(r['dur'] for r in S), mx(r['dur'] for r in S),
        med([r['disp'] for r in S]), mn(r['disp'] for r in S), mx(r['disp'] for r in S), sum(r['disp'] > 0.3 for r in S), sum(r['disp'] > 1 for r in S)))
print('  speed <=0.3 m/s (duration s, position step m, vertical part m):', [(round(r['dur'], 1), round(r['disp'], 2), round(r['dh'], 2)) for r in R if r['vmax'] is not None and r['vmax'] <= 0.3])
s3 = [r for r in rows if r['kind'] == '3']
print('status-3 runs', len(s3), 'all reports at zero position in', sum(r['zero'] == r['n'] for r in s3),
      '| orientation step at the first tracking report after each run, with its duration (s, deg):',
      [(round(r['dur'], 1), round(r['jump'], 1)) for r in s3 if r['jump'] is not None])
