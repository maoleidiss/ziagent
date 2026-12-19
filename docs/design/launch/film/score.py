"""Synthesize the ZiAgent launch film's voice-free, original stereo score."""
from array import array
from math import exp, pi, sin
from pathlib import Path
from random import Random
import sys
import wave

RATE = 44100
SECONDS = 43
TAU = 2 * pi
rng = Random(4428)
left = array("f", [0]) * (SECONDS * RATE)
right = array("f", left)

def note(at, midi, duration, gain, pan, voice):
    start = round(at * RATE)
    frequency = 440 * 2 ** ((midi - 69) / 12)
    phase = rng.random() * TAU
    for i in range(min(round(duration * RATE), len(left) - start)):
        t = i / RATE
        progress = t / duration
        decay = max(0, 1 - progress)
        if voice == "pad":
            envelope = min(1, t / 0.6) * decay ** 0.65
            sample = sin(TAU * frequency * t + phase) + 0.21 * sin(TAU * 2.004 * frequency * t)
        elif voice == "click":
            envelope = min(1, t / .012) * exp(-20 * t)
            sample = sin(TAU * (frequency * t + 5 * (1 - exp(-16 * t))))
        else:
            envelope = min(1, t / .018) * decay ** 2
            sample = sin(TAU * frequency * t) + .28 * sin(TAU * frequency * 2.01 * t) * exp(-5 * t)
        value = envelope * sample * gain
        left[start + i] += value * (1 - pan)
        right[start + i] += value * pan

chords = [(45, 57, 60, 64), (41, 53, 60, 67), (48, 55, 60, 64), (43, 55, 62, 69)]
for measure in range(18):
    at = measure * 2.4
    chord = chords[measure % len(chords)]
    for i, pitch in enumerate(chord):
        note(at, pitch, 4.25, .038 if i else .085, .24 + .17 * i, "pad")
    for beat, degree in enumerate((1, 3, 2, 3)):
        if measure == 0 and beat < 2:
            continue
        note(at + .32 + .48 * beat, chord[degree] + 12, 1.25, .08, .26 + .17 * beat, "bell")
    if 2 <= measure <= 14:
        for beat in (0, 1.2):
            note(at + beat, 30, .55, .16, .5, "click")
for cut in (4.5, 14, 21, 28, 35):
    note(cut, 28, .75, .19, .5, "click")
    note(cut + .05, 81, 1.4, .07, .68, "bell")

pcm = array("h")
for i, (a, b) in enumerate(zip(left, right)):
    t = i / RATE
    fade = min(1, t / .25, (SECONDS - t) / 2)
    pcm.extend((round(a * 31500 * fade), round(b * 31500 * fade)))
with wave.open(str(Path(sys.argv[1])), "wb") as soundtrack:
    soundtrack.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
    soundtrack.writeframes(pcm.tobytes())
