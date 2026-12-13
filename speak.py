"""Says the text on standard input in the assistant's own voice. Used by reminders and automations.

    python speak.py --voices    hear every voice and pick one
"""
import json
import re
import sys

import sounddevice as sd

import headset
from voice_io import OUT_RATE, ROOT, Synth, speakable

cfg = json.loads((ROOT / "config.json").read_text(encoding="utf-8"))
try:
    sd.default.device = (None, headset.index(sd, headset.speakers(), "max_output_channels"))
except RuntimeError:
    pass  # just connecting: use the Windows default
if "--voices" in sys.argv:
    names = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"]
    synth = Synth(cfg)
    while True:
        for name in names:
            print(name, flush=True)
            synth.style = synth.tts.get_voice_style(name)
            sd.play(synth.render(
                "Hey, good to hear you. How's your day been so far?"), OUT_RATE, blocking=True)
        pick = input("Type the one you like (for example F3), or just press Enter to hear them again: ").strip().upper()
        if pick in names:
            cfg["voice"] = pick
            (ROOT / "config.json").write_text(json.dumps(cfg, indent=2) + "\n", encoding="utf-8")
            print(f"Saved. Hamza will use {pick} from now on.")
            sys.exit()
text = speakable(sys.stdin.buffer.read().decode("utf-8-sig"))
synth = Synth(cfg)
for sentence in re.split(r"(?<=[.!?])\s+", text):
    if re.search(r"\w", sentence):
        sd.play(synth.render(sentence), OUT_RATE, blocking=True)
