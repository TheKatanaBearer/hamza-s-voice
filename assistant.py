"""Hamza: a spoken conversation with Claude Code, which controls the PC through the helper tools.

    python assistant.py          talk to it
    python assistant.py --background   no window; waits until it hears "Hamza" (what start.cmd and Windows sign-in use)
    python assistant.py --text   type instead of talking (same tools, same confirmations)

Claude's words are spoken sentence by sentence while it is still writing, and the user can interrupt at any time.
"""
import datetime
import hashlib
import json
import os
import pathlib
import queue
import random
import re
import shutil
import subprocess
import sys
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parent
STATE, PENDING, APPROVED = ROOT / "state", ROOT / "state/pending", ROOT / "state/approved"
NAME = "Hamza"
# How speech recognition tends to write the name. _MAYBE are ordinary words, so they need a "hey" or a "you there".
_NAME = (r"(?:(?:kh|[htpf])?[auo]{1,2}m+[zs](?:a+h?|u+h?|oo?|eh?|a[ir]|er|el|a?th|ack|at)s?|h[au]n[zs](?:ah?|u|o)|"
         r"(?:h[auo]m+|comes?)\W?z(?:ah?|uh|ay))(?!['’]s\b)")
_MAYBE = r"(?:h[au]m+[zs]?|hans|hands|homes|hamsters?|hampers?|tom\W?s(?:ay)?|come\W?z(?:ach?|ap|ero))"
_HEY = r"(?:hey|hay|hi|ok|okay|hello|yo)"
WAKE = re.compile(rf"^\W*(?:(?:{_HEY}|so|and)\W+)?(?:{_NAME}|{_MAYBE})\b\W*", re.I)
# While waiting, only these wake it: the name itself, or a sound-alike that is clearly a call.
CALLED = re.compile(rf"^\W*(?:(?:{_HEY}|so)\W+)?{_NAME}\b|^\W*{_HEY}\W+{_MAYBE}\b|"
                    rf"^\W*{_MAYBE}\W+(?:are )?you (?:there|up|awake|here|listening)\b", re.I)
# The name in the middle of a longer stretch, when a video or somebody else was talking just before the user.
CALLED_LATE = re.compile(rf"(?:[.?!,]\W*|\b{_HEY}\W+)(?={_NAME}\b)", re.I)
CALLED_LAST = re.compile(rf"\W+{_NAME}\W*$", re.I)
THERE = re.compile(r"\W*(?:(?:are )?you (?:there|up|awake|here|around|listening)|wake up|hello|hi|hey)\W*", re.I)
OFF = re.compile(r"\W*(?:turn yourself off|shut yourself (?:down|off)|switch yourself off|turn off yourself)(?: please)?\W*", re.I)
BYE = re.compile(rf"\W*(?:good ?bye|bye|bye bye|exit|quit|stop listening)(?:\W+(?:{_NAME}|for now))?\W*", re.I)
ENOUGH = re.compile(r"\W*(?:never ?mind|that'?s all|stop|stop talking|be quiet|shush|wait|hold on|okay stop|enough)\W*", re.I)
# Switching model is handled here, not by Claude: "switch to Opus", "use Haiku", "change your model to Sonnet and ...".
MODELS = ("haiku", "sonnet", "opus", "fable")
# How speech recognition tends to write each name, accepted only inside a switching phrase.
HEARD = {"haiku": r"haikus?|hiku|hai ?ku|high ?(?:coo|ku)|hei[kg][uo]|haigu|haikyu|hikiyu|hiq", "sonnet": r"sonn?[aei]ts?|sunn?[ie]t(?:s|te)?",
         "opus": r"opust?|opa|opas|oppa|oppas|opis|opes", "fable": r"fables?|fabel|favel"}
_MODEL = r"(?:(?P<name>" + "|".join(HEARD.values()) + r")|(?:default|normal|usual) model)"
_AFTER = r"(?:\W*\d+|\W+(?:five|point|two|model|please|now|again|instead|for now))*(?:\W+(?:and|then)\W+(?P<rest>.+?))?\W*"
_ASK = r"\W*(?:(?:please|can you|could you|will you|would you|okay|now|let'?s|i want you to|i want to|i'?d like you to)\W+)*"
SWITCH = re.compile(_ASK + r"(?:switch(?:ed|es)?|changed?|swap(?:ped)?|go|moved?|used?|set)(?:\W+(?:over|back|the|your|my|yourself|to|models?|claude|cloud))*\W+"
                    + _MODEL + _AFTER, re.I)
SWITCH_WHICH = re.compile(_ASK + r"(?:switch(?:ed|es)?|changed?|swap(?:ped)?)\W+(?:(?:the|your|my|to|a|another|different)\W+)*models?(?:\W+to(?:\W+\w+){1,2})?(?:\W+(?:please|now))*\W*", re.I)
JUST_MODEL = re.compile(r"\W*(?:(?:to|use|the|claude|cloud)\W+)*" + _MODEL + _AFTER, re.I)
WHICH_MODEL = re.compile(r"\W*(?:what|which)(?:'s| is)?\W+(?:(?:the|your|claude|current|ai)\W+)*model\b"
                         r"(?:\W+(?:are|you|is|this|using|running|on|right|now|currently|at|the|moment))*\W*", re.I)
SENTENCE = re.compile(r"[.!?…]+[\"')]*\s+|\n+")
NO_WINDOW = subprocess.CREATE_NO_WINDOW


class TextIO:
    """Typed stand-in for VoiceIO, used by --text and for testing."""
    speaking = user_talking = False

    def say(self, text):
        pass

    def hush(self):
        pass

    def resume(self):
        pass

    def close(self):
        pass


class Claude:
    """One long-lived Claude Code process. Its output arrives in the shared inbox."""

    def __init__(self, cfg, inbox):
        self.cfg, self.inbox, self.proc, self.n, self.fresh = cfg, inbox, None, 0, True
        self.model = cfg["model"]

    def start(self):
        """Launch the process. It costs nothing until the first message is sent."""
        exe = shutil.which("claude") or str(pathlib.Path.home() / ".local/bin/claude.exe")
        env = dict(os.environ, VOICE_SESSION="1", MSYS_NO_PATHCONV="1")
        env.pop("VOICE_UNATTENDED", None)
        self.proc = subprocess.Popen(
            [exe, "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
             "--include-partial-messages", "--model", self.model, "--effort", self.cfg["effort"],
             "--setting-sources", "project", "--strict-mcp-config", "--disable-slash-commands",
             "--permission-mode", "dontAsk", "--tools", "Bash,Read,Write,Edit,WebSearch,WebFetch",
             "--append-system-prompt-file", str(ROOT / "assistant-prompt.md")],
            cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, encoding="utf-8", creationflags=NO_WINDOW)
        threading.Thread(target=self._read, args=(self.proc,), daemon=True).start()
        self.fresh = True

    @staticmethod
    def preamble():
        notes = STATE / "notes.md"
        return (f"[Session start, {datetime.datetime.now():%A %d %B %Y %H:%M}. Notes the user asked you to remember:\n"
                f"{notes.read_text(encoding='utf-8') if notes.exists() else 'none yet'}]\n")

    def _read(self, proc):
        for line in proc.stdout:
            try:
                e = json.loads(line)
            except ValueError:
                continue
            kind = e.get("type")
            if kind == "stream_event":
                d = e["event"].get("delta", {})
                if d.get("type") == "text_delta":
                    self.inbox.put(("text", d["text"], proc))
                elif e["event"].get("type") == "content_block_stop":
                    self.inbox.put(("block_end", None, proc))
            elif kind == "assistant":
                for part in e["message"]["content"]:
                    if part.get("type") == "tool_use":
                        self.inbox.put(("tool", part["input"], proc))
            elif kind == "result":
                self.inbox.put(("result", e, proc))
        self.inbox.put(("dead", None, proc))

    def alive(self):
        return self.proc is not None and self.proc.poll() is None

    def _write(self, msg):
        self.proc.stdin.write(json.dumps(msg) + "\n")
        self.proc.stdin.flush()

    def send(self, text):
        if not self.alive():
            self.start()
        if self.fresh:
            text, self.fresh = self.preamble() + text, False
        self._write({"type": "user", "message": {"role": "user", "content": text}})

    def interrupt(self):
        self.n += 1
        self._write({"type": "control_request", "request_id": f"stop-{self.n}", "request": {"subtype": "interrupt"}})

    def use(self, model):
        """Change model from the next message on; the conversation carries over."""
        self.model = model
        if self.alive():
            self.n += 1
            self._write({"type": "control_request", "request_id": f"model-{self.n}",
                         "request": {"subtype": "set_model", "model": model}})

    def stop(self):
        if self.proc:
            self.proc.kill()
            self.proc = None


class Assistant:
    def __init__(self, cfg, text_mode=False, background=False):
        self.cfg, self.text_mode, self.background = cfg, text_mode, background
        self.last_heard = time.monotonic()
        self.inbox = queue.Queue()
        self.claude = Claude(cfg, self.inbox)
        self.report, self.awake_until = [], 0.0
        self.came_from = None  # the model to return to if the one just chosen turns out not to work
        self.choosing = False  # just asked "which model?"
        self.doing, self.heard, self.missed = None, ("", 0.0), ("", 0.0)  # for the orb
        for folder in (PENDING, APPROVED):
            self.clear(folder)
        if text_mode:
            self.io = TextIO()
        else:
            print("Waking up...", flush=True)
            from voice_io import VoiceIO
            self.io = VoiceIO(cfg, self.inbox)
            self.io.show_live = self.for_us

    @staticmethod
    def clear(folder):
        folder.mkdir(parents=True, exist_ok=True)
        for f in folder.iterdir():
            f.unlink()

    def say(self, text):
        if re.search(r"\w", text):  # a bare full stop means Claude chose to say nothing
            print(f"{NAME}: {text.strip()}", flush=True)
            self.io.say(text)

    def you(self, text):
        self.heard = text, time.monotonic()
        print(f"You: {text}", flush=True)

    # ---- the orb ----
    def switched(self, on):
        """The user clicked the orb or the tray icon. On = listening at once, without the name."""
        self.awake_until = time.monotonic() + self.cfg["follow_up_seconds"] if on else 0.0
        if not on:
            self.io.hush()
            if self.doing:  # also drop what it was working on or asking about
                self.inbox.put(("utt", "stop", time.monotonic()))

    def always_on(self):
        return self.text_mode or not (self.cfg["wake_word"] or self.background)

    def for_us(self, started, text, seconds):
        """Are these words, still being spoken, meant for Hamza? The first moments are needed to find out."""
        return bool(self.always_on() or self.doing or started < self.awake_until or self.called(text) or seconds < 2.5)

    def view(self):
        """What is going on right now: (state, words to show, how much of the conversation time is left, loudness)."""
        io, now = self.io, time.monotonic()
        awake = self.always_on() or bool(self.doing) or now < self.awake_until
        ours = io.user_talking and (awake or io.started < self.awake_until or self.called(io.partial))
        recent = self.heard[0] if now - self.heard[1] < 6 or self.doing else ""
        if not io.active:
            return "off", "", 0, 0
        if ours:
            return "hearing", io.partial, 0, io.mic_level
        if io.speaking and not io.paused:
            return "speaking", recent, 0, io.voice_level
        if self.doing:
            return self.doing, recent, 0, 0
        if awake:
            if now - io.too_faint < 3:
                return "faint", "", 0, 0
            left = 1 if self.always_on() else (self.awake_until - now) / self.cfg["follow_up_seconds"]
            return "listening", recent, left, 0
        if now - self.missed[1] < 4:
            return "missed", self.missed[0], 0, 0
        return "asleep", "", 0, 0

    # ---- hearing ----
    def hear(self, timeout=None):
        """Next thing the user says, as (text, time they began), or None on timeout."""
        if self.text_mode:
            return input("You: ").strip(), time.monotonic()
        end = timeout and time.monotonic() + timeout
        while True:
            try:
                kind, data, extra = self.inbox.get(timeout=0.2)
                if kind == "utt":
                    return data, extra
            except queue.Empty:
                if end and time.monotonic() > end and not self.io.user_talking:
                    return None

    def wait_quiet(self):
        """Let the voice finish. If the user talks over it, stop and return what they said."""
        while self.io.speaking:
            try:
                kind, data, _ = self.inbox.get(timeout=0.05)
            except queue.Empty:
                continue
            if kind == "utt":
                self.io.hush()
                self.you(data)
                return data
        return None

    # ---- one exchange ----
    def turn(self, text):
        self.doing = "thinking"
        try:
            return self._turn(text)
        finally:
            self.doing = None

    def _turn(self, text):
        """Send text to Claude and speak the answer as it arrives. Returns the next utterance if interrupted."""
        prefix = "".join(f"[Since your last reply: {r}]\n" for r in self.report)
        self.report = []
        self.claude.send(prefix + text)
        proc, began, buf, nudges, last = self.claude.proc, time.monotonic(), "", 0, time.monotonic()
        stopped_for, spoke, acted = None, False, False

        def flush(everything=False):
            nonlocal buf, spoke
            if any(PENDING.iterdir()):  # the confirmation question comes next; nothing Claude adds may blur it
                buf = ""
                return
            while m := SENTENCE.search(buf):
                sentence, buf = buf[:m.end()], buf[m.end():]
                self.say(sentence)
                spoke = True
            if not spoke and len(buf) > 45 and (m := re.search(r"(?<=.{12})[,;:]\s|\s[–—]\s", buf)):
                self.say(buf[:m.end()])  # long opening sentence: start on its first clause
                buf, spoke = buf[m.end():], True
            if everything and buf.strip():
                self.say(buf)
                buf, spoke = "", True

        while True:
            try:
                kind, data, extra = self.inbox.get(timeout=0.5)
            except queue.Empty:
                quiet = time.monotonic() - max(last, getattr(self.io, "last_sound", 0))
                if time.monotonic() - began > 300 or (stopped_for and time.monotonic() - last > 6):
                    self.claude.stop()  # stuck: the next request starts a fresh session
                    self.clear(PENDING)
                    if not stopped_for:
                        self.say("That's taking far too long, so I stopped it.")
                    return stopped_for
                if quiet > 7 + nudges * 8 and not self.io.speaking and not stopped_for:
                    self.say("Still on it." if nudges % 2 == 0 else "Almost there.")
                    nudges, last = nudges + 1, time.monotonic()
                continue
            if kind == "utt":
                if self.is_yes(data) and any(PENDING.iterdir()):
                    self.io.resume()
                    continue  # an early yes: the question has not been asked yet, so it does not count
                self.io.hush()
                self.you(data)
                last = time.monotonic()
                if not stopped_for:
                    self.claude.interrupt()
                    stopped_for = data
                else:
                    stopped_for += " " + data
                continue
            if extra is not proc:
                continue  # left over from an earlier process
            if kind == "dead":
                self.claude.proc = None
                if not stopped_for:
                    self.say("Sorry, I lost my train of thought. Could you say that again?")
                return stopped_for
            if kind == "result":
                if stopped_for:
                    self.clear(PENDING)
                    self.report.append("The user interrupted you; they did not hear the rest, and anything queued was dropped")
                    return stopped_for
                back, self.came_from = self.came_from, None
                if back and data.get("is_error"):  # for example a model this account cannot use
                    print(f"   ({self.claude.model} failed: {str(data.get('result'))[:200]})", flush=True)
                    self.say(f"{self.spoken(self.claude.model)} isn't working for me right now, so I'm back on {self.spoken(back)}.")
                    self.claude.use(back)
                    self.clear(PENDING)
                    return None if spoke or acted else text  # ask again, unless part of it was already done
                flush(True)
                for d in data.get("permission_denials") or []:
                    print(f"   (blocked: {json.dumps(d.get('tool_input'))[:200]})")
                if not spoke and not any(PENDING.iterdir()):
                    self.say(data.get("result") or "Sorry, something went wrong there.")
                return None
            if stopped_for:
                continue
            last = time.monotonic()
            if kind == "text":
                self.doing = "thinking"
                buf += data
                flush()
            elif kind == "block_end":
                flush(True)
            elif kind == "tool":
                acted, self.doing = True, "working"
                print(f"   > {json.dumps(data, ensure_ascii=False)[:200]}", flush=True)

    # ---- confirmation ----
    @staticmethod
    def is_yes(answer):
        return bool(re.match(r"^\W*yes\b", answer, re.I)) and not re.search(
            r"\b(no|not|don'?t|stop|wait|cancel|never|but)\b", answer, re.I)

    @staticmethod
    def is_no(answer):
        return bool(re.search(r"\b(no|nope|nah|not|don'?t|stop|wait|cancel|never ?mind)\b", answer, re.I))

    def ask_yes(self, description):
        """Only a clear yes that began after the question was fully spoken counts."""
        self.say(description)
        self.say("Should I go ahead?")
        for attempt in range(2):
            while self.io.speaking:  # talking over the question can only refuse it; otherwise it is asked to the end
                try:
                    kind, early, _ = self.inbox.get(timeout=0.05)
                except queue.Empty:
                    continue
                if kind == "utt":
                    print(f"   (during the question: {early})", flush=True)
                    if self.is_no(early):
                        return False
                    self.io.resume()
            asked = time.monotonic()
            while True:
                heard = self.hear(12)
                if heard is None:
                    return False
                answer, began = heard
                print(f"   (answer: {answer})", flush=True)
                if self.is_no(answer):
                    return False
                if began >= asked - 0.1:
                    break
            if self.is_yes(answer):
                return True
            if attempt == 0:
                self.say("I just need a yes or a no.")
        return False

    def confirm_pending(self):
        """Ask about each queued action. Only this method can approve one."""
        try:
            self._confirm_pending()
        finally:
            self.doing = None

    def _confirm_pending(self):
        for f in sorted(PENDING.iterdir()):
            item = json.loads(f.read_text(encoding="utf-8"))
            f.unlink()
            self.doing = "asking"
            if not self.ask_yes(item["description"]):
                self.io.hush()
                self.say("No problem, I'll leave it.")
                self.report.append(f"NOT done, the user did not say yes: {item['description']}")
                continue
            self.doing = "working"
            self.io.say("Okay.")
            args = [item["args"]] if isinstance(item["args"], str) else item["args"]
            digest = hashlib.sha256("\0".join([item["tool"], *args]).encode()).hexdigest().upper()
            (APPROVED / digest).touch()
            try:
                r = subprocess.run(["powershell", "-NoProfile", "-File", str(ROOT / "tools" / item["tool"]), *args],
                                   cwd=ROOT, env=dict(os.environ, VOICE_SESSION="1"), capture_output=True,
                                   text=True, encoding="utf-8", errors="replace", timeout=180, creationflags=NO_WINDOW)
                out, ok = (r.stdout + r.stderr).strip(), r.returncode == 0
            except subprocess.TimeoutExpired:
                out, ok = "it took too long.", False
            (APPROVED / digest).unlink(missing_ok=True)
            print(f"   ({out[:500]})", flush=True)
            if not ok:
                self.say("That didn't work. " + out.replace("ERROR: ", "")[:200])
            elif item["tool"] in ("system.ps1", "code.ps1") and len(out) < 250:
                self.say(out)
            else:
                self.say(random.choice(["Done.", "All done."]))
            self.report.append(f"The user said yes to: {item['description']} Result: {out[:4000]}")

    # ---- choosing the model ----
    @staticmethod
    def spoken(model):
        """"claude-opus-5-5" or "opus" -> "Opus"."""
        return next((m.capitalize() for m in MODELS if m in model.lower()), model)

    def model_command(self, text):
        """Handle "switch to Opus" and the like. Returns (handled, anything else that was asked for)."""
        choosing, self.choosing = self.choosing, False
        if WHICH_MODEL.fullmatch(text):
            self.say(f"I'm on {self.spoken(self.claude.model)}.")
            return True, None
        m = SWITCH.fullmatch(text) or (choosing and JUST_MODEL.fullmatch(text))
        if not m and SWITCH_WHICH.fullmatch(text):
            self.choosing = True
            self.say("Sure, which one? Haiku, Sonnet, Opus or Fable?")
            return True, None
        if not m:
            return False, None
        model = next((k for k, v in HEARD.items() if m["name"] and re.fullmatch(v, m["name"], re.I)), self.cfg["model"])
        if self.spoken(model) == self.spoken(self.claude.model):
            self.say(f"I'm already on {self.spoken(model)}.")
        else:
            self.came_from = self.came_from or self.claude.model
            if self.spoken(self.came_from) == self.spoken(model):
                self.came_from = None  # back where we started
            self.claude.use(model)
            print(f"   (model: {model})", flush=True)
            self.say(f"Okay, I'm on {self.spoken(model)} now.")
        return True, m["rest"]

    # ---- the conversation ----
    def called(self, text):
        """Was the assistant addressed by name?"""
        return bool(CALLED.match(text) or (len(text.split()) <= 7 and CALLED_LAST.search(text)))

    def rest(self):
        """Back to waiting for the name, with a fresh session ready so the next answer is quick."""
        self.awake_until = 0.0
        self.claude.stop()
        self.claude.start()

    def run(self):
        follow, text = self.cfg["follow_up_seconds"], None
        if self.background:
            self.claude.start()
            if "--hello" in sys.argv:
                self.say("Yeah, I'm here.")
                self.awake_until = time.monotonic() + follow
        else:
            text = self.turn("[The user just opened the app. Greet them in one short, natural sentence, with no tools. "
                             "Use their name only if your notes have it.]") or self.wait_quiet()
            self.awake_until = time.monotonic() + follow
        while True:
            if text is None:
                try:
                    heard = self.hear(600 if self.background else None)
                except (EOFError, KeyboardInterrupt):
                    break
                if heard is None:  # quiet for ten minutes: forget the old conversation
                    if not self.claude.fresh or not self.claude.alive():
                        self.rest()
                    continue
                text, began = heard
                late = list(CALLED_LATE.finditer(text))
                if late and not (self.always_on() or began < self.awake_until or self.called(text)):
                    text = text[late[-1].end():]
                if not (self.text_mode or began < self.awake_until or self.called(text)
                        or not (self.cfg["wake_word"] or self.background)):
                    # Not for us: never stored or sent. A short one shows by the orb for a moment, in case
                    # it was the name, misheard.
                    if len(text.split()) <= 8:
                        self.missed = text, time.monotonic()
                    self.io.resume()
                    text = None
                    continue
                self.io.hush()  # if this interrupted something, the voice is still paused and would stay silent
                if not self.text_mode:
                    self.you(text)
            self.last_heard = time.monotonic()
            self.awake_until = self.last_heard + follow
            if self.called(text):
                text = CALLED_LAST.sub("", WAKE.sub("", text)).strip()
            if not text or THERE.fullmatch(text):
                self.say(random.choice(["Yeah, I'm here.", "Hey, what's up?", "I'm here."] if text else ["Yeah?", "I'm here."]))
                text = self.wait_quiet()
                continue
            if OFF.fullmatch(text):
                self.say("Okay, turning myself off.")
                self.wait_quiet()
                break
            if BYE.fullmatch(text):
                self.say("Bye for now.")
                text = self.wait_quiet()
                if not self.background:
                    break
                self.rest()
                continue
            if ENOUGH.fullmatch(text):
                text = None
                continue
            try:
                handled, rest = self.model_command(text)
                if handled:
                    text = rest or self.wait_quiet()
                    self.awake_until = time.monotonic() + follow
                    continue
                text = self.turn(text)
                if text is None and any(PENDING.iterdir()):
                    self.confirm_pending()
                text = text or self.wait_quiet()
            except KeyboardInterrupt:
                break
            except Exception as e:
                print(f"   (error: {e!r})", flush=True)
                self.claude.stop()
                self.clear(PENDING)
                self.say("Sorry, something went wrong there. Try me again?")
                text = None
            self.last_heard = time.monotonic()
            self.awake_until = self.last_heard + follow
        self.claude.stop()
        self.io.close()

    def quit(self):
        self.claude.stop()
        os._exit(0)


def main():
    background = "--background" in sys.argv
    if background:  # no window, so keep a small log instead
        log = STATE / "assistant.log"
        STATE.mkdir(exist_ok=True)
        old = log.read_text(encoding="utf-8", errors="replace")[-200_000:] if log.exists() else ""
        log.write_text(old, encoding="utf-8")
        sys.stdout = sys.stderr = open(log, "a", encoding="utf-8", errors="replace", buffering=1)
        print(f"--- started {datetime.datetime.now():%Y-%m-%d %H:%M}")
    else:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    config = json.loads((ROOT / "config.json").read_text(encoding="utf-8"))
    text_mode = "--text" in sys.argv
    if not text_mode:
        import background as bg
        if not bg.only_copy():
            print(f'{NAME} is already on. Just say "{NAME}".')
            return
    a = Assistant(config, text_mode, background)
    if not text_mode:
        orb = bg.Orb(a.view, a.switched, config.get("orb", "bottom-right"))
        tray = bg.Tray(a.quit, orb) if background else None
        threading.Thread(target=bg.supervise, daemon=True, args=(
            a.io, tray, orb, lambda: time.monotonic() < a.awake_until, lambda: a.last_heard)).start()
    if background:
        print(f"ready {datetime.datetime.now():%H:%M:%S}")
    a.run()


if __name__ == "__main__":
    try:
        main()
    finally:
        sys.stdout.flush()
    os._exit(0)  # the audio library's background threads have nothing left to save
