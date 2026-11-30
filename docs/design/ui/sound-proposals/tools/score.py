"""The score shared by proposals B and C (version 5): what each scene plays, independent of the instruments.

Version 5 keeps the scenes outside the setup from version 4 and makes the setup simple again (the owner: the
direction-to-pitch mapping is bad because people swing in different orders; the setup does not need more
complexity or variation; simple UI sounds are the intuitive ones, as in every reference). Two options for the
marks, to be chosen by listening:
- flat: every success plays the same sound (C over F), varied only by the runtime jitter;
- ladder: the successes climb the F major scale one step each (F G A B flat C D E), and the 8th success, the
  area-done chord, lands on the high F: eight successes make one octave.
Every area uses the same F; the area-done chord keeps the step that settles (B flat -> A, an inner voice), which
"done" also ends with.
Elsewhere: families by note count and rhythm on one pulse (quarter = 240 BPM, eighth = 125 ms), Brewster et al.
"""

EIGHTH = 0.125
SIXTEENTH = EIGHTH / 2
GRACE = 0.04  # a grace note before the beat (Material's notification example: about 42 ms)

# the setup: one chord (F) for every area
FLOOR = 'F2'                 # the low string under every setup sound
BED = ('F3', 'C4')           # a soft open fifth
MARK_FLAT = 'C5'             # option "flat": every success
LADDER = ['F4', 'G4', 'A4', 'Bb4', 'C5', 'D5', 'E5']   # option "ladder": successes 1-7; the 8th is the area-done chord
AREA_TONES = ['F4', 'C5', 'F5']                         # the area-done chord, with the top F completing the octave
AREA_SUS = ('Bb4', 'A4')                                # its inner voice settles one eighth later (4 -> 3)
START_TONES = ('F2', 'C4')                              # area start: the root low and the fifth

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


def all_names():
    return (['setup-mark'] + ['setup-mark-%d' % i for i in range(1, 8)] + ['setup-area-done', 'setup-area-start'] +
            ['done', 'stop', 'attention', 'connect', 'disconnect'])
