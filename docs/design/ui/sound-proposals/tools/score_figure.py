"""Draw the shared score (score.py) as a picture: the two options for the marks over the 8 successes of an area,
and the figure of every scene as notes on a time x pitch grid. usage: python3 score_figure.py out.png [--adopted]
--adopted draws only what the owner chose (option 2 for the marks, the C pitches): sound.md and shots/sound-score.png."""
import sys
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
from matplotlib.patches import Rectangle
import sfxkit as k
import score as S

plt.rcParams['font.family'] = ['Noto Sans CJK JP', 'DejaVu Sans']
INK, MUTE, ACC, NOISE = '#15171a', '#8a919c', '#c0392b', '#9db4d0'
m = k.midi

fig = plt.figure(figsize=(13, 11))
gs = fig.add_gridspec(3, 3, hspace=0.62, wspace=0.22)


def successes(pos, title, tones, note):
    """Marks over the 8 successes of one area: x = the success number, the 8th is the area-done chord."""
    ax = fig.add_subplot(gs[pos])
    for i, n in enumerate(tones):
        ax.add_patch(Rectangle((i + 1 - 0.3, m(n) - 0.45), 0.6, 0.9, color=INK))
        ax.add_patch(Rectangle((i + 1 - 0.3, m(S.FLOOR) - 0.45), 0.6, 0.9, color=MUTE))
    for t in S.AREA_TONES:
        ax.add_patch(Rectangle((8 - 0.3, m(t) - 0.45), 0.6, 0.9, color=ACC))
    ax.add_patch(Rectangle((8 - 0.3, m(S.FLOOR) - 0.45), 0.6, 0.9, color=MUTE))
    ax.set_xlim(0.4, 8.6)
    ax.set_ylim(m('C2'), m('C6'))
    ax.set_xticks(range(1, 9))
    ax.set_xticklabels([str(i) for i in range(1, 8)] + ['8\n済んだ'], fontsize=7)
    ax.set_yticks([m(x) for x in ('C2', 'F2', 'C4', 'F4', 'C5', 'F5')])
    ax.set_yticklabels(['C2', 'F2', 'C4', 'F4', 'C5', 'F5'], fontsize=7)
    ax.set_xlabel('成功の回数（1 回ごとに 3 秒弱）', fontsize=8)
    ax.set_title(title, fontsize=9.5, loc='left')
    ax.text(0.01, 0.02, note, transform=ax.transAxes, fontsize=7.5, color=MUTE)
    for sp in ('top', 'right'):
        ax.spines[sp].set_visible(False)


def panel(pos, title, notes, noise=(), xmax=0.6, lo='C3', hi='C6', note=''):
    ax = fig.add_subplot(gs[pos])
    for t, n, dur, kind in notes:
        y = m(n) if isinstance(n, str) else n
        col = {'main': INK, 'accent': ACC, 'floor': MUTE, 'ghost': '#c9ced6'}[kind]
        ax.add_patch(Rectangle((t, y - 0.45), dur, 0.9, color=col))
    for t0, t1, y0, y1 in noise:
        ax.fill_between([t0, t1], [m(y0)] * 2, [m(y1)] * 2, color=NOISE, alpha=0.45, lw=0)
    ax.set_xlim(0, xmax)
    ax.set_ylim(m(lo), m(hi))
    ax.set_yticks([m(x) for x in (lo, 'F4', hi) if m(lo) <= m(x) <= m(hi)])
    ax.set_yticklabels([x for x in (lo, 'F4', hi) if m(lo) <= m(x) <= m(hi)], fontsize=7)
    ax.set_xticks([0, S.EIGHTH, 2 * S.EIGHTH, 3 * S.EIGHTH, 4 * S.EIGHTH])
    ax.set_xticklabels(['0', '', '0.25', '', '0.5 秒'], fontsize=7)
    ax.grid(axis='x', color='#e3e6ea', lw=0.6)
    ax.set_title(title, fontsize=9.5, loc='left')
    if note:
        ax.text(0.01, 0.02, note, transform=ax.transAxes, fontsize=7.5, color=MUTE)
    for s in ('top', 'right'):
        ax.spines[s].set_visible(False)


ADOPTED = '--adopted' in sys.argv[2:]
if ADOPTED:
    successes((0, slice(0, 2)), '印（成功 1 回に 1 音）\nファから 1 段ずつ上がり、8 回目でエリアが済んだの和音（上のファ）', S.LADDER,
              '灰色: 低いファ。赤: エリアが済んだの和音。8 回で 1 オクターブ（ファ〜ファ）')
else:
    successes((0, 0), '印（案 1: 全部同じ）\nどの成功も同じ音（ド）', [S.MARK_FLAT] * 7, '灰色: 低いファ。赤: エリアが済んだの和音')
    successes((0, 1), '印（案 2: 上がる）\nファから 1 段ずつ上がり、8 回目で上のファ', S.LADDER, '8 回で 1 オクターブ（ファ〜ファ）')
sus, res = S.AREA_SUS
panel((0, 2), 'エリアが済んだ（8 回目）\nファの和音と、シ♭ → ラの解決',
      [(0.012 * j, t, 0.55, 'main') for j, t in enumerate(S.AREA_TONES)] +
      [(0, sus, S.EIGHTH, 'accent'), (S.EIGHTH, res, 0.45, 'accent'), (0, S.FLOOR, 0.6, 'floor')],
      lo='C2', note='赤: 内声のシ♭がラに下りて落ち着く')
panel((1, 0), 'エリアの始まり\nこする音が左から右へ → 低いファと 5 度',
      [(0.24, S.FLOOR, 0.35, 'floor'), (0.24, S.START_TONES[1], 0.3, 'main')], noise=[(0.0, 0.24, 'C5', 'C6')], lo='C2',
      note='青: 向きを変える動き（音程のない音）')
panel((1, 1), 'できた\nC7 を上がり、シ♭ → ラで F に解決',
      [(t, n, S.SIXTEENTH if j < 3 else S.EIGHTH, 'main') for j, (n, t) in enumerate(S.DONE_RUN)] +
      [(S.DONE_LAND, S.DONE_TOP, 0.3, 'accent')] + [(S.DONE_LAND, n, 0.3, 'floor') for n in S.DONE_CHORD[:4]] +
      [(0, 'C3', S.DONE_LAND, 'floor')], lo='C2', hi='C6', xmax=0.65)
panel((1, 2), '見てほしい\n4 音の呼びかけ（8・8・16・16 分音符）',
      [(t, n, S.SIXTEENTH * 0.9 if j == 2 else (0.3 if j == 3 else S.EIGHTH * 0.8), 'accent' if j in (0, 3) else 'main')
       for j, (n, t) in enumerate(S.ATTENTION)], lo='C4', hi='C7', note='5 度下がり、3 度上がり、上の音をもう一度')
a, b = S.PAIR
panel((2, 0), 'つながった\n前打音のあと、2 音のうなりが消えて合う',
      [(0, S.PAIR_GRACE, S.GRACE, 'main'), (S.GRACE, a, 0.3, 'main'), (S.GRACE, b, 0.3, 'main'),
       (S.GRACE + 0.09, S.FLOOR, 0.2, 'floor')], noise=[(S.GRACE, S.GRACE + 0.09, 'F4', 'A4')], lo='C2',
      note='青: 音程がずれてうなる所')
panel((2, 1), '切れた\n合った 2 音がずれてうなり、低いドが短く切れる',
      [(0, a, 0.3, 'main'), (0, b, 0.3, 'main'), (S.EIGHTH, S.PAIR_DROP, 0.08, 'accent')],
      noise=[(0.05, 0.3, 'F4', 'A4')], lo='C2', note='青: ずれていく所。全体が暗くなる')
panel((2, 2), '止まった\n不協和の 3 回、遅くなりながら沈む',
      [(t, m(n) + semis, 0.06 if j < 2 else 0.3, 'accent' if i == 1 else 'main')
       for j, (t, semis, db) in enumerate(S.STOP_HITS) for i, n in enumerate(S.STOP_CLUSTER)] +
      [(S.STOP_HITS[-1][0], 'F2', 0.3, 'floor')], lo='C2', hi='C5', note='ファ・シ・ド（3 全音と半音）。メロディーはない')
fig.suptitle('OpenUT の音の楽譜（C の音色）。横は時間（目盛りは 8 分音符 = 125 ミリ秒）、縦は音の高さ' if ADOPTED else
             'B と C に共通の楽譜（第 5 版）。横は時間（目盛りは 8 分音符 = 125 ミリ秒）、縦は音の高さ（C の高さ。B のガラスの音は 1 オクターブ上）',
             fontsize=11, x=0.01, ha='left')
plt.savefig(sys.argv[1], dpi=110, bbox_inches='tight')
print(sys.argv[1])
