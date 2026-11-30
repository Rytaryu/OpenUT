"""The score shared by proposals B and C (version 4): what each scene plays, independent of the instruments.

Why it looks like this (details and references in README chapter 3):
- Families by timbre, register and rhythm; rhythms as different as possible, with different numbers of notes;
  the first note accented, the last one longer (Brewster et al., earcon guidelines).
- Every scene sits on one pulse (quarter = 240 BPM, eighth = 125 ms) like the Switch HOME menu, but each scene
  has its own figure: 1 note (marks), swell + 1 (area start), chord + resolution (area done), grace + long
  (connect), long + clipped (disconnect), 3 slowing hits (stop), 4-note call (attention), 5-note cadence (done).
- The setup walks a chord progression, one chord per area: F - Dm - Bb - C7 (low scan), the same again
  (high scan), and "done" resolves C7 to F. Progress is heard as harmony, not as a pitch ladder.
- A mark tells which direction succeeded: down = the lowest chord tone, up = the highest (pitch height),
  left and right = the middle tones, also panned (the Bose AR hints are the same motif placed left or right).
  The second success of a direction adds the octave above: that direction is complete.
- The identity cell is a step down that settles (a suspension resolving): area done plays it on every chord,
  and "done" ends with B flat -> A, the dominant seventh resolving into F (the Meta FirstHand success also
  resolves a suspension, B flat -> C over F).
- Paired states are related, mirrored motifs (Material Design: sound choreography): connect tunes in
  (two voices beating, then locking in tune), disconnect drifts out of tune and is cut off.
"""

EIGHTH = 0.125
SIXTEENTH = EIGHTH / 2
GRACE = 0.04  # a grace note before the beat (Material's notification example: about 42 ms)

# one chord per area; tones are written in the register of proposal C (B plays its glass voice an octave up)
CHORDS = {
    'f':  dict(name='F',   roman='I',  root='F2', bed=('F3', 'C4'),  tones=dict(down='F4', left='A4', right='C5', up='E5'),
               sus=('Bb4', 'A4')),   # 4 -> 3
    'dm': dict(name='Dm7', roman='vi', root='D2', bed=('D3', 'A3'),  tones=dict(down='D4', left='F4', right='A4', up='C5'),
               sus=('G4', 'F4')),    # 4 -> 3
    'bb': dict(name='Bbmaj7', roman='IV', root='Bb1', bed=('Bb2', 'F3'), tones=dict(down='Bb3', left='D4', right='F4', up='A4'),
               sus=('C5', 'Bb4')),   # 9 -> 8 (its 4th, E flat, is outside the key)
    'c7': dict(name='C7',  roman='V7', root='C2', bed=('C3', 'G3'),  tones=dict(down='C4', left='E4', right='G4', up='Bb4'),
               sus=('F4', 'E4')),    # 4 -> 3
}
AREA_CHORDS = ['f', 'dm', 'bb', 'c7', 'f', 'dm', 'bb', 'c7']   # areas 0-3 low, 4-7 high
DIRECTIONS = ['down', 'left', 'right', 'up']
PAN = dict(down=0.0, left=-0.75, right=0.75, up=0.0)

# "done": the dominant seventh rises on sixteenths (C E G) and an eighth (B flat), then B flat falls to A over F
DONE_RUN = [('C5', 0.0), ('E5', SIXTEENTH), ('G5', 2 * SIXTEENTH), ('Bb5', 3 * SIXTEENTH)]
DONE_LAND = 3 * SIXTEENTH + EIGHTH          # 312.5 ms
DONE_TOP = 'A5'
DONE_CHORD = ['F2', 'C3', 'F3', 'A3', 'C4', 'E4', 'G4']

# attention: a call of four notes, eighth eighth sixteenth sixteenth: down a fifth, up a third, the top repeated
ATTENTION = [('C6', 0.0), ('F5', EIGHTH), ('A5', 2 * EIGHTH), ('A5', 2 * EIGHTH + SIXTEENTH)]

# connect / disconnect: the same dyad (F and A) over F
PAIR = ('F4', 'A4')
PAIR_GRACE = 'C4'       # connect: the grace note a fourth below
PAIR_DROP = 'C3'        # disconnect: the clipped low note after an eighth
TUNE_CENTS = 35         # how far apart the two voices are when they are out of tune

# stop: a dissonant cluster (F, B, C: a tritone and a minor second) hit three times, slowing and sagging
STOP_CLUSTER = ('F3', 'B3', 'C4')
STOP_HITS = [(0.0, 0.0, 0.0), (0.07, -1.0, -3.0), (0.18, -2.0, -2.0)]   # (time s, semitones, dB)


def mark_name(chord, direction, n):
    return 'setup-mark-%s-%s-%d' % (chord, direction, n)


def all_names():
    names = []
    for c in CHORDS:
        names += [mark_name(c, d, n) for n in (1, 2) for d in DIRECTIONS]
        names += ['setup-area-done-%s' % c, 'setup-area-start-%s' % c]
    return names + ['done', 'stop', 'attention', 'connect', 'disconnect']
