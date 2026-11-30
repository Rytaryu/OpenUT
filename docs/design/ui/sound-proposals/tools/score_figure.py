"""Draw the shared score (score.py) as a picture: the chord of each area with the four direction tones, and the
figure of every scene as notes on a time x pitch grid. usage: python3 score_figure.py out.png"""
import sys
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
from matplotlib.patches import Rectangle
import sfxkit as k
import score as S

plt.rcParams['font.family'] = ['Noto Sans CJK JP', 'DejaVu Sans']
INK, MUTE, ACC, NOISE = '#15171a', '#8a919c', '#c0392b', '#9db4d0'
DIRJ = dict(down='下', left='左', right='右', up='上')
m = k.midi

fig = plt.figure(figsize=(13, 12.5))
gs = fig.add_gridspec(4, 3, height_ratios=[1.3, 1, 1, 1], hspace=0.62, wspace=0.22)

# 1. the progression
ax = fig.add_subplot(gs[0, :])
for a, c in enumerate(S.AREA_CHORDS):
    ch = S.CHORDS[c]
    ax.add_patch(Rectangle((a - 0.42, m(ch['root']) - 0.5), 0.84, 1, color=MUTE, alpha=0.5))
    for d in S.DIRECTIONS:
        y = m(ch['tones'][d])
        ax.plot(a + {'down': 0, 'left': -0.22, 'right': 0.22, 'up': 0}[d], y, 'o', color=INK, ms=7)
        ax.text(a + {'down': 0, 'left': -0.22, 'right': 0.22, 'up': 0}[d], y + 1.3, DIRJ[d], ha='center', fontsize=8, color=INK)
    ax.text(a, 30.5, '%s（%s）' % (ch['name'], ch['roman']), ha='center', fontsize=10, color=INK)
    ax.text(a, 26.0, 'エリア %d' % a, ha='center', fontsize=8, color=MUTE)
ax.axvline(3.5, color=MUTE, lw=0.8, ls='--')
ax.text(1.5, 81.5, '低い位置（しゃがむ）', ha='center', fontsize=9, color=MUTE)
ax.text(5.5, 81.5, '高い位置（立つ）', ha='center', fontsize=9, color=MUTE)
ax.annotate('', xy=(8.35, m('F2')), xytext=(7.6, m('C2')), arrowprops=dict(arrowstyle='->', color=ACC))
ax.text(8.45, m('F2') + 2, 'できた: C7 → F に解決', fontsize=9, color=ACC)
ax.set_xlim(-0.6, 9.6)
ax.set_ylim(24, 84)
ax.set_yticks([m(n) for n in ['C2', 'F2', 'C3', 'F3', 'C4', 'F4', 'C5', 'F5']])
ax.set_yticklabels(['C2', 'F2', 'C3', 'F3', 'C4', 'F4', 'C5', 'F5'], fontsize=8)
ax.set_xticks([])
ax.set_title('セットアップの和音の進行（1 つのエリアに 1 つの和音）\n印の高さは方向で決まる: 下 = 根音、左 = 3 度、右 = 5 度、上 = 7 度（灰色は低音）', fontsize=10, loc='left')
for s in ('top', 'right'):
    ax.spines[s].set_visible(False)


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


F = S.CHORDS['f']
panel((1, 0), '印 1 回目（F の和音、上）\n1 つの音',
      [(0, F['tones']['up'], 0.35, 'main'), (0, 'F2', 0.4, 'floor')], note='方向で高さ。左右は左右にも寄せる')
panel((1, 1), '印 2 回目（同じ方向）\n1 つの音＋オクターブ上',
      [(0, F['tones']['up'], 0.35, 'main'), (0, k.midi(F['tones']['up']) + 12, 0.35, 'accent'), (0, 'F2', 0.4, 'floor')], hi='C7',
      note='その方向が済んだ')
sus, res = F['sus']
panel((1, 2), 'エリアが済んだ（F）\n和音と、4 → 3 の解決',
      [(0.012 * j, t, 0.55, 'main') for j, t in enumerate([t for t in F['tones'].values() if t != res])] +
      [(0, sus, S.EIGHTH, 'accent'), (S.EIGHTH, res, 0.45, 'accent'), (0, 'F2', 0.6, 'floor')],
      lo='C2', note='赤: シ♭ がラに下りて落ち着く')
panel((2, 0), 'エリアの始まり\nこする音が左から右へ → 低い根音と 5 度',
      [(0.24, 'F2', 0.35, 'floor'), (0.24, F['bed'][1], 0.3, 'main')], noise=[(0.0, 0.24, 'C5', 'C6')], lo='C2',
      note='青: 向きを変える動き（音程のない音）')
panel((2, 1), 'できた\nC7 を上がり、シ♭ → ラで F に解決',
      [(t, n, S.SIXTEENTH if j < 3 else S.EIGHTH, 'main') for j, (n, t) in enumerate(S.DONE_RUN)] +
      [(S.DONE_LAND, S.DONE_TOP, 0.3, 'accent')] + [(S.DONE_LAND, n, 0.3, 'floor') for n in S.DONE_CHORD[:4]] +
      [(0, 'C3', S.DONE_LAND, 'floor')], lo='C2', hi='C6', xmax=0.65)
panel((2, 2), '見てほしい\n4 音の呼びかけ（8・8・16・16 分音符）',
      [(t, n, S.SIXTEENTH * 0.9 if j == 2 else (0.3 if j == 3 else S.EIGHTH * 0.8), 'accent' if j in (0, 3) else 'main')
       for j, (n, t) in enumerate(S.ATTENTION)], lo='C4', hi='C7', note='5 度下がり、3 度上がり、上の音をもう一度')
a, b = S.PAIR
panel((3, 0), 'つながった\n前打音のあと、2 音のうなりが消えて合う',
      [(0, S.PAIR_GRACE, S.GRACE, 'main'), (S.GRACE, a, 0.3, 'main'), (S.GRACE, b, 0.3, 'main'),
       (S.GRACE + 0.09, 'F2', 0.2, 'floor')], noise=[(S.GRACE, S.GRACE + 0.09, 'F4', 'A4')], lo='C2',
      note='青: 音程がずれてうなる所')
panel((3, 1), '切れた\n合った 2 音がずれてうなり、低いドが短く切れる',
      [(0, a, 0.3, 'main'), (0, b, 0.3, 'main'), (S.EIGHTH, S.PAIR_DROP, 0.08, 'accent')],
      noise=[(0.05, 0.3, 'F4', 'A4')], lo='C2', note='青: ずれていく所。全体が暗くなる')
panel((3, 2), '止まった\n不協和の 3 回、遅くなりながら沈む',
      [(t, m(n) + semis, 0.06 if j < 2 else 0.3, 'accent' if i == 1 else 'main')
       for j, (t, semis, db) in enumerate(S.STOP_HITS) for i, n in enumerate(S.STOP_CLUSTER)] +
      [(S.STOP_HITS[-1][0], 'F2', 0.3, 'floor')], lo='C2', hi='C5', note='ファ・シ・ド（3 全音と半音）。メロディーはない')
fig.suptitle('B と C に共通の楽譜（第 4 版）。横は時間（目盛りは 8 分音符 = 125 ミリ秒）、縦は音の高さ（C の高さ。B のガラスの音は 1 オクターブ上）',
             fontsize=11, x=0.01, ha='left')
plt.savefig(sys.argv[1], dpi=110, bbox_inches='tight')
print(sys.argv[1])
