"""Everything that touches sound: microphone, echo cancellation, turn-taking, speech to text, text to speech.

All of it runs on this PC. The microphone stays open while the assistant talks; echo cancellation removes
its own voice, so the user can interrupt at any moment.
"""
import collections
import os
import pathlib
import queue
import re
import threading
import time

import numpy as np

import headset

ROOT = pathlib.Path(__file__).resolve().parent
MODELS = ROOT / "models"
os.environ.setdefault("SUPERTONIC_CACHE_DIR", str(MODELS / "supertonic"))
os.environ.setdefault("HF_HOME", str(MODELS / "hf"))
os.environ.setdefault("HF_HUB_DISABLE_SYMLINKS_WARNING", "1")
os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")

OUT_RATE, MIC_RATE, VAD_WINDOW = 48000, 16000, 512
OUT_BLOCK, MIC_BLOCK = OUT_RATE // 100, MIC_RATE // 100  # 10 ms, the echo canceller's frame size

# Short openers rendered once and then played with no delay at all.
CACHED = ["On it.", "Sure.", "Let me check.", "One sec.", "Let me look.", "Okay.", "Got it.", "Done.", "All done.",
          "Still on it.", "Almost there.", "Yeah?", "I'm here.", "Yeah, I'm here.", "Hey, what's up?", "Okay, turning myself off.", "No problem, I'll leave it.", "Bye for now.",
          "Should I go ahead?", "I just need a yes or a no."]

# If the last word is one of these, the user is probably only pausing.
UNFINISHED = re.compile(r"(?:\b(?:and|but|or|so|to|the|a|an|of|with|for|because|in|on|at|my|your|if|that|then|like|um+|uh+|"
                        r"is|are|from|about|into|called|named|which)\W*|,)$", re.I)
LEADS = (9, 11)  # of the 16 blocks kept from before speech was noticed
STEP = VAD_WINDOW / MIC_RATE
FAR = 0.22  # within one utterance, anything this much quieter than its loudest speech is somebody else, or a video
# Listener noises: the assistant should keep talking through these.
BACKCHANNEL = re.compile(r"^\W*(?:m+h*m*|mm+[\s-]*h+m+|uh[\s-]*huh|huh|hm+|ah+|oh+|okay|ok|yeah|right|cool|nice|wow|um+|uh+)\W*$", re.I)


def speakable(text):
    """Turn written text into something that sounds right aloud."""
    text = re.sub(r"https?://(?:www\.)?([^/\s]+)\S*", r"\1", text)

    def path(m):
        parts = [p for p in m.group(0).rstrip("\\. ").split("\\") if p]
        name = re.sub(r"\.(\w{1,5})$", r" dot \1", parts[-1])
        where = f" in the {parts[-2]} folder" if len(parts) > 2 else ""
        return f"{name}{where} on drive {parts[0][0].upper()}"
    text = re.sub(r"\b[A-Za-z]:\\(?:[^\\/:*?\"<>|\r\n]+\\)*(?:[^\\/:*?\"<>|\r\n]*\.\w{1,5}\b|[^\\/:*?\"<>|\s,]+)", path, text)
    text = re.sub(r"[*_`#|~<>\[\]{}]+", " ", text).replace("&", " and ")
    return re.sub(r"\s+", " ", text).strip()


class NearVoice:
    """Tells the user, who is close to the microphone, from people talking further away.

    It learns how loud the room is and only lets through speech that clearly stands out from it."""

    def __init__(self, ratio):
        self.ratio, self.room, self.level, self.open_for = ratio, collections.deque(maxlen=250), 0.0, 0
        self.loudest, self.held = [], 0  # levels in the current utterance, bridging short gaps between words

    def __call__(self, block, speech):
        now = float(np.sqrt(np.mean(block * block)))
        self.level = max(now, 0.75 * self.level + 0.25 * now)
        if len(self.room) < 30:  # first second: just learn the room
            self.room.append(now)
            return False
        limit = max(0.002, self.ratio * (float(np.percentile(self.room, 75)) if self.room else 0.0))
        near = speech and self.level > limit * (0.6 if self.open_for else 1.0)
        self.open_for = self.open_for + 1 if near else 0
        if not near or self.open_for > 400:  # 13 s without a break is the room, not a sentence
            self.room.append(now)
        if near:
            self.loudest = (self.loudest if self.open_for > 1 or self.held else []) + [now]
            self.held = 13
        else:
            self.held = max(0, self.held - 1)
        return near

    def peak(self):
        """How loud the loudest speech of this utterance is."""
        return float(np.mean(sorted(self.loudest)[-8:])) if len(self.loudest) >= 8 else 0.0

    def was_user(self):
        """After an utterance: was it long and loud enough to be someone at the microphone?"""
        top = sorted(self.loudest)[-8:]
        room = float(np.percentile(self.room, 75)) if self.room else 0.0
        stands_out = float(np.mean(top)) / max(room, 1e-4) / self.ratio
        n = len(self.loudest)  # a quick "no" or "stop" is short, so it has to be clearly louder
        return (n >= 10 and stands_out > 1.4) or (n >= 4 and stands_out > 1.9)


class Synth:
    """Supertonic, a small neural voice that runs faster than real time on this CPU."""

    def __init__(self, cfg):
        from supertonic import TTS
        self.tts = TTS(intra_op_num_threads=4)
        self.style = self.tts.get_voice_style(cfg["voice"])
        self.name = cfg["voice"]
        self.speed, self.steps = cfg["speech_speed"], cfg["voice_quality"]
        self.cache = {}

    def warm(self):
        """Render the openers once per voice and keep them on disk."""
        f = MODELS / f"phrases-{self.name}-{self.speed}-{self.steps}.npz"
        if f.exists():
            with np.load(f) as z:
                self.cache = {CACHED[int(k)]: z[k] for k in z.files} if len(z.files) == len(CACHED) else {}
        if not self.cache:
            self.cache = {t: self.render(t) for t in CACHED}
            np.savez(f, **{str(i): self.cache[t] for i, t in enumerate(CACHED)})
        self.render("Warming up.")

    def render(self, text):
        import soxr
        if text in self.cache:
            return self.cache[text]
        a, _ = self.tts.synthesize(text, self.style, total_steps=self.steps, speed=self.speed, lang="en")
        a = np.squeeze(a).astype(np.float32)
        loud = np.flatnonzero(np.abs(a) > 0.01)  # trim the model's own padding; _speak_loop adds a natural gap
        if len(loud):
            a = a[max(0, loud[0] - 800):loud[-1] + 2500]
        return soxr.resample(a, self.tts.sample_rate, OUT_RATE).astype(np.float32)


class VoiceIO:
    """Events go to self.inbox: ("utt", text, time_the_user_started_speaking)."""

    def __init__(self, cfg, inbox):
        import sherpa_onnx
        import sounddevice as sd
        from livekit import rtc
        self.cfg, self.inbox, self.rtc = cfg, inbox, rtc
        loading = threading.Thread(target=self._load_voice)
        loading.start()

        m = MODELS / "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8"
        self.asr = sherpa_onnx.OfflineRecognizer.from_transducer(
            encoder=str(m / "encoder.int8.onnx"), decoder=str(m / "decoder.int8.onnx"), joiner=str(m / "joiner.int8.onnx"),
            tokens=str(m / "tokens.txt"), num_threads=4, model_type="nemo_transducer")
        self.transcribe(np.zeros(MIC_RATE, np.float32))
        v = sherpa_onnx.VadModelConfig()
        v.silero_vad.model = str(MODELS / "silero_vad.onnx")
        v.silero_vad.threshold = cfg["mic_sensitivity"]
        v.silero_vad.min_silence_duration = 0.1
        v.silero_vad.min_speech_duration = 0.1
        v.sample_rate = MIC_RATE
        self.vad = sherpa_onnx.VoiceActivityDetector(v, buffer_size_in_seconds=60)
        self.apm = rtc.AudioProcessingModule(echo_cancellation=True, high_pass_filter=True,
                                             noise_suppression=cfg["noise_suppression"],
                                             auto_gain_control=not cfg["noise_suppression"])  # it would boost the crowd
        self.near = NearVoice(cfg["noise_margin"]) if cfg["noise_suppression"] else lambda block, speech: speech

        loading.join()
        self.lock = threading.Lock()
        self.play, self.paused, self.generation = collections.deque(), False, 0
        self.pending_tts, self.last_sound = 0, 0.0
        self.texts, self.mic_q, self.ref_q = queue.Queue(), queue.Queue(), queue.Queue()
        self.user_talking, self.first_audio = False, None
        # For the orb: how loud each side is, when this utterance began, its words so far, and one that was too faint.
        self.mic_level = self.voice_level = self.started = self.too_faint = 0.0
        self.partial, self.current, self.settled, self.pausing, self.deciding = "", None, None, False, False
        self.show_live = lambda started, text, seconds: False  # should these words be written out as they are spoken?
        self.sd, self.active, self.last_mic, self.opened = sd, False, 0.0, False
        self.mic = self.out = self.using = None
        if self.wanted():
            try:
                self.open()
            except Exception as e:  # just connected, perhaps; background.supervise keeps trying
                print(f"   (sound not ready: {e})", flush=True)
        for target in (self._speak_loop, self._listen_loop, self._live_loop):
            threading.Thread(target=target, daemon=True).start()

    def wanted(self):
        """The (microphones, speakers) to use now, or None if there is no such microphone."""
        return headset.choose(self.cfg.get("listen_on", "auto"), self.cfg["mic"])

    def open(self):
        """Start the microphone and speakers that are wanted at this moment."""
        using = self.wanted()
        if not using:
            raise RuntimeError("the microphone is not connected")
        if self.opened:
            self.sd._terminate()
            self.sd._initialize()
        self.opened = True
        mic = headset.index(self.sd, using[0], "max_input_channels")
        out = headset.index(self.sd, using[1], "max_output_channels")
        self.out = self.sd.OutputStream(samplerate=OUT_RATE, channels=1, blocksize=OUT_BLOCK, dtype="float32",
                                        latency="low", device=out, callback=self._on_play)
        self.mic = self.sd.InputStream(samplerate=MIC_RATE, channels=1, blocksize=MIC_BLOCK, dtype="float32",
                                       latency="low", device=mic, callback=self._on_mic)
        self.apm.set_stream_delay_ms(int((self.out.latency + self.mic.latency) * 1000))
        self.out.start()
        self.mic.start()
        self.last_mic, self.using, self.active = time.monotonic(), using, True
        print(f"   (listening on {self.sd.query_devices(self.mic.device)['name']}, "
              f"speaking on {self.sd.query_devices(self.out.device)['name']})", flush=True)

    def shut(self):
        self.active = self.user_talking = False
        self.hush()
        for stream in (self.mic, self.out):
            try:
                stream.close()
            except Exception:
                pass

    def _on_mic(self, data, frames, t, status):
        self.last_mic = time.monotonic()
        self.mic_q.put(data[:, 0].copy())

    def _load_voice(self):
        self.synth = Synth(self.cfg)
        self.synth.warm()

    # ---- speaking ----
    def say(self, text):
        text = speakable(text)
        if self.active and re.search(r"\w", text):  # with no speakers open it would wait to be heard for ever
            with self.lock:
                self.pending_tts += 1
            self.texts.put((self.generation, text))

    def _speak_loop(self):
        while True:
            gen, text = self.texts.get()
            try:
                if gen == self.generation:
                    audio = self.synth.render(text)
                    gap = np.zeros(int(OUT_RATE * (0.18 if text[-1] in ".!?" else 0.05)), np.float32)
                    with self.lock:
                        if gen == self.generation:
                            self.play.extend([audio, gap])
            except Exception as e:
                print(f"   (voice problem: {e})")
            finally:
                with self.lock:
                    self.pending_tts -= 1

    def _on_play(self, out, frames, t, status):
        block = np.zeros(frames, np.float32)
        with self.lock:
            filled = 0
            while not self.paused and self.play and filled < frames:
                a = self.play[0]
                n = min(len(a), frames - filled)
                block[filled:filled + n] = a[:n]
                filled += n
                if n == len(a):
                    self.play.popleft()
                else:
                    self.play[0] = a[n:]
        self.voice_level = float(np.sqrt(np.mean(block * block))) if filled else 0.0
        if filled:
            self.last_sound = time.monotonic()
            if self.first_audio is None:
                self.first_audio = self.last_sound
        out[:, 0] = block
        self.ref_q.put(block)

    @property
    def speaking(self):
        with self.lock:
            return bool(self.play or self.pending_tts)

    def hush(self):
        """Stop talking now and forget what was still to be said."""
        with self.lock:
            self.generation += 1
            self.play.clear()
            self.paused = False

    def resume(self):
        """Carry on talking after a pause that turned out not to matter."""
        self.paused = False

    # ---- listening ----
    def transcribe(self, audio):
        s = self.asr.create_stream()
        s.accept_waveform(MIC_RATE, audio)
        self.asr.decode_stream(s)
        return s.result.text.strip()

    def transcribe_turn(self, chunks, quiet):
        """chunks = blocks of one utterance, the last `quiet` of them silent. A lone "yes" is often lost
        when surrounded by room noise, so if a short answer comes out empty, cut it closer and try again."""
        text = self.transcribe(np.concatenate(chunks))
        if len(chunks) < 60 and re.fullmatch(r"\W*(?:yeah\W*)?", text, re.I):
            for lead in LEADS:
                if len(chunks) <= lead:
                    break
                tight = chunks[lead:max(lead + 1, len(chunks) - max(0, quiet - 5))]
                if again := self.transcribe(np.concatenate(tight)):
                    return again
        return text

    def _clean(self, block):
        frame = lambda a, rate: self.rtc.AudioFrame(
            (np.clip(a, -1, 1) * 32767).astype(np.int16).tobytes(), rate, 1, len(a))
        while not self.ref_q.empty():
            self.apm.process_reverse_stream(frame(self.ref_q.get(), OUT_RATE))
        f = frame(block, MIC_RATE)
        self.apm.process_stream(f)
        return np.frombuffer(f.data, np.int16).astype(np.float32) / 32768

    def _live_loop(self):
        """Write out what is being said while it is being said. Only for show: the finished text comes from _listen.
        It decodes a few seconds at a time, so it stays quick however long the user talks."""
        mine, kept, start, n = None, "", 0, 0
        while True:
            time.sleep(0.15)
            chunks = self.current
            if chunks is None:
                mine = None
                continue
            if chunks is not mine:
                mine, kept, start, n = chunks, "", 0, 0
            settled = self.settled
            if settled and settled[0] is chunks and settled[2] > start:  # the proper text up to the last pause
                kept, start = settled[1] + " ", settled[2]
            now = len(chunks)
            if self.pausing or self.deciding or now - max(n, start) < 12 or not self.show_live(self.started, self.partial, now * STEP):
                continue
            began = time.monotonic()
            try:
                n, text = now, kept + self.transcribe(np.concatenate(chunks[start:now]))
            except Exception as e:
                print(f"   (live text problem: {e!r})", flush=True)
                continue
            if self.current is chunks and not self.pausing:
                self.partial = text
            if (n - start) * STEP > 4:
                kept, start = text + " ", n
            time.sleep(min(1.0, time.monotonic() - began))  # leave the processor some air

    def _decode_loop(self, jobs, results):
        mine, base, done = None, "", 0  # a long request is transcribed in pieces: its text up to block `done`
        while True:
            job = jobs.get()
            while not jobs.empty():  # the user went on talking: only the newest matters
                job = jobs.get()
            n, chunks, first, end, quiet = job
            if chunks is not mine:
                mine, base, done = chunks, "", 0
            self.deciding = True
            try:
                if first > done:  # what came before was somebody else
                    base, done = "", first
                text = (base + " " + self.transcribe_turn(chunks[done:end], quiet)).strip()
                if (end - done) * STEP > 6:
                    base, done = text, end
            except Exception as e:  # if this thread died, nothing would ever be heard again
                print(f"   (recognition problem: {e!r})", flush=True)
                text = base
            self.deciding = False
            if text and self.current is chunks:
                self.settled = (chunks, text, end)
                if self.show_live(self.started, text, end * STEP):
                    self.partial = text
            results[n] = text

    def _listen_loop(self):
        jobs, results = queue.Queue(), {}
        threading.Thread(target=self._decode_loop, args=(jobs, results), daemon=True).start()
        while True:
            try:
                self._listen(jobs, results)
            except Exception as e:
                print(f"   (listening problem, starting again: {e!r})", flush=True)
                self.current, self.user_talking = None, False
                self.resume()
                time.sleep(0.2)

    def _listen(self, jobs, results):
        before = collections.deque(maxlen=16)  # half a second, so the first word is never clipped
        floor, floor_until = 0.0, 0.0  # for a while after the user spoke, much quieter voices are not the user
        window, chunks, levels, job = np.zeros(0, np.float32), None, [], max(results, default=0) + 1000
        silence, voiced, started, asked, interrupted = 0.0, 0.0, 0.0, False, False
        step, gate = STEP, self.cfg["noise_suppression"]
        while True:
            window = np.concatenate([window, self._clean(self.mic_q.get())])
            if len(window) < VAD_WINDOW:
                continue
            block, window = window[:VAD_WINDOW], window[VAD_WINDOW:]
            self.vad.accept_waveform(block)
            talking = self.near(block, self.vad.is_speech_detected())
            while not self.vad.empty():
                self.vad.pop()
            self.mic_level = float(np.sqrt(np.mean(block * block)))

            if chunks is None:
                before.append(block)
                if not talking or (self.near.level < floor and time.monotonic() < floor_until) if gate else not talking:
                    continue
                chunks, silence, voiced, asked, interrupted = list(before), 0.0, 0.0, False, False
                levels = [0.0] * len(chunks)
                started = self.started = time.monotonic() - 0.2
                self.partial, self.current, self.pausing, self.user_talking = "", chunks, False, True
                continue
            chunks.append(block)
            levels.append(self.near.level if gate else 1.0)
            faint = FAR * self.near.peak() if gate else 0.0
            if talking and levels[-1] >= faint:
                silence, voiced, asked = 0.0, voiced + step, False
                if voiced > 0.22 and not interrupted and self.speaking and self.cfg["interruptible"]:
                    interrupted, self.paused = True, True  # go quiet first, decide what it was afterwards
            else:
                silence += step
            self.pausing = silence >= 0.12
            if self.pausing and not asked:  # start transcribing before we are sure the user has finished
                job, asked = job + 1, True
                results.clear()
                # A quieter voice may have been talking before the user began: leave that part out.
                first = next((i for i, x in enumerate(levels) if x >= faint * 1.6 and x > 0), 0)
                jobs.put((job, chunks, max(0, first - 16), len(chunks), round(silence / step)))
            text = results.get(job) if asked else None
            if text is None and len(chunks) * step < 40:
                continue
            enough = self.cfg["pause_seconds"] + (0.4 if len(chunks) * step > 8 else 0)  # long requests have longer pauses
            if text is not None and silence + 0.1 < (max(1.3, enough) if UNFINISHED.search(text) else enough):
                continue
            chunks = self.current = None
            self.user_talking = False
            before.clear()
            text = text or ""
            if gate:
                if not self.near.was_user():
                    if re.search(r"\w", text):
                        self.too_faint = time.monotonic()
                    text = ""  # a scrap of someone else's conversation
                elif re.search(r"\w", text):
                    floor, floor_until = FAR * self.near.peak(), time.monotonic() + 15
                self.near.loudest, self.near.held = [], 0
            if interrupted and (not re.search(r"\w", text) or BACKCHANNEL.match(text)):
                self.resume()  # a cough or an "mm-hm": carry on where we were
                continue
            if re.search(r"\w", text):
                self.heard_at = time.monotonic()
                self.inbox.put(("utt", text, started))

    def close(self):
        self.shut()
