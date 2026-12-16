"""Per-zone table for findings-2026-12-13-bundles.md 4.3 (#870, deliverable 3).
Reads the facing.json of every bundle (openut bundle facing), keeps for each night and tracker the bundle
with the longest tracking time (nights under 10 minutes are dropped), and writes one row per zone the
tracker stayed in for 10 s or more, with the losses whose direction just before the loss falls in that zone.
usage: zones.py RES_DIR OUT_DIR   (no positions are written: zones are direction and height bins)"""
import json, glob, os, sys, csv, collections
res, out = sys.argv[1], sys.argv[2]
best = {}
for f in sorted(glob.glob(os.path.join(res, '*', 'facing.json'))):
    name = os.path.basename(os.path.dirname(f))
    collected, tracker = name[:8], name.rsplit('_', 1)[1]
    try:
        d = json.load(open(f))
    except Exception:
        continue
    for n in d.get('nights', []):
        key = (n['night'], tracker)
        if n['tracking_s'] < 600:
            continue
        if key not in best or n['tracking_s'] > best[key][1]['tracking_s']:
            best[key] = (collected, n)
rows, summary = [], []
for (night, tracker) in sorted(best):
    collected, n = best[(night, tracker)]
    per = collections.defaultdict(lambda: [0, 0, 0.0])
    for l in n['losses']:
        dirn = l.get(l.get('dir_from') or 'held') if l.get('dir_from') else None
        if not l.get('counted') or not dirn or l.get('height_m') is None:
            continue
        k = (dirn['heading'], dirn['elev'], l['height_m'])
        per[k][0] += 1
        per[k][1] += 1 if l['duration_s'] >= 60 else 0
        per[k][2] += l['duration_s']
    bins = {(b['heading'], b['elev'], b['height_m']): b for b in n['bins']}
    nb = 0
    for k in sorted(set(bins) | set(per)):
        b = bins.get(k)
        stay = b['tracking_s'] if b else 0.0
        if stay < 10 and k not in per:
            continue
        nb += 1 if stay >= 10 else 0
        rows.append([night, tracker, collected, k[0], k[1], k[2], round(stay, 1),
                     b.get('inlier_median') if b else '', b.get('inlier_p10') if b else '',
                     per[k][0] if k in per else 0, per[k][1] if k in per else 0, round(per[k][2], 1) if k in per else 0])
    summary.append([night, tracker, collected, round(n['tracking_s'] / 3600, 2), nb,
                    sum(v[0] for v in per.values()), sum(v[1] for v in per.values())])
os.makedirs(out, exist_ok=True)
with open(os.path.join(out, 'zones.csv'), 'w', newline='') as fh:
    w = csv.writer(fh)
    w.writerow(['night', 'tracker', 'collected', 'heading_deg', 'elev_deg', 'height_m', 'tracking_s',
                'inlier_median', 'inlier_p10', 'losses', 'long_losses', 'lost_s'])
    w.writerows(rows)
with open(os.path.join(out, 'summary.tsv'), 'w') as fh:
    for s in summary:
        fh.write('\t'.join(map(str, s)) + '\n')
print('rows', len(rows), 'night-tracker', len(summary), 'zones with losses', sum(1 for r in rows if r[9]))
