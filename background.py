"""Running quietly in the background: one copy at a time, tray icon, and when the microphone may be open."""
import ctypes
import json
import pathlib
import subprocess
import sys
import threading
import time

user32, kernel32 = ctypes.windll.user32, ctypes.WinDLL("kernel32", use_last_error=True)
kernel32.CreateMutexW.restype = ctypes.c_void_p
user32.OpenInputDesktop.restype = ctypes.c_void_p
user32.CloseDesktop.argtypes = [ctypes.c_void_p]
_mutex = None


def only_copy():
    """False if the assistant is already running."""
    global _mutex
    _mutex = kernel32.CreateMutexW(None, False, "Local\\ClaudeVoiceAssistant")
    return ctypes.get_last_error() != 183


def locked():
    d = user32.OpenInputDesktop(0, False, 0x0100)
    if d:
        user32.CloseDesktop(d)
    return not d


class _LastInput(ctypes.Structure):
    _fields_ = [("size", ctypes.c_uint), ("tick", ctypes.c_uint)]


def idle_seconds():
    i = _LastInput(8, 0)
    user32.GetLastInputInfo(ctypes.byref(i))
    return ((kernel32.GetTickCount() - i.tick) & 0xFFFFFFFF) / 1000


def on_battery():
    import psutil
    b = psutil.sensors_battery()
    return bool(b and not b.power_plugged)


class Orb:
    """Keeps orb.py, the picture on the screen, up to date. It is a separate program so that drawing never disturbs
    the sound. Also notes in the log when the conversation goes to sleep and wakes, which explains any silence."""
    PHASE = {"off": "microphone off", "asleep": 'asleep, waiting for "Hamza"', "missed": 'asleep, waiting for "Hamza"'}

    def __init__(self, view, switched, place):
        self.view, self.switched, self.place, self.shown, self.proc = view, switched, place or "bottom-right", bool(place), None
        self.off, self.changed = False, threading.Event()  # switched off by the user; tells supervise not to wait
        threading.Thread(target=self._run, daemon=True).start()

    def toggle(self):
        """Switch everything off, or on again. Also wakes a microphone that had closed by itself."""
        on = self.off or self.view()[0] == "off"
        self.off = not on
        self.switched(on)
        self.changed.set()

    def _clicks(self, proc):
        for line in proc.stdout:
            if line.strip() == "click":
                try:
                    self.toggle()
                except Exception as e:
                    print(f"   (orb problem: {e!r})", flush=True)

    def _run(self):
        last, phase, failures = None, None, 0
        while True:
            time.sleep(0.07)
            try:
                state, text, left, level = ("off", "", 0, 0) if self.off else self.view()
                now = self.PHASE.get(state, "awake")
                if now != phase:
                    phase = now
                    print(f"   ({time.strftime('%H:%M:%S')} {now})", flush=True)
                if not self.shown or failures > 5:
                    if self.proc:
                        self.proc.kill()
                        self.proc = last = None
                    continue
                if self.proc is None or self.proc.poll() is not None:
                    failures, last = failures + (self.proc is not None), None
                    self.proc = subprocess.Popen(
                        [str(pathlib.Path(sys.executable).with_name("python.exe")),
                         str(pathlib.Path(__file__).with_name("orb.py")), self.place],
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8",
                        creationflags=subprocess.CREATE_NO_WINDOW)
                    threading.Thread(target=self._clicks, args=(self.proc,), daemon=True).start()
                message = json.dumps([state, text, round(left, 2), round(level, 3)])
                if message != last:
                    last = message
                    self.proc.stdin.write(message + "\n")
                    self.proc.stdin.flush()
            except Exception as e:
                failures += 1
                if failures <= 5:
                    print(f"   (orb problem: {e!r})", flush=True)
                time.sleep(1)


class Tray:
    """Icon by the clock: orange = listening for "Hamza", green = in conversation, grey = microphone off."""
    COLOURS = {"listening": "#d97757", "talking": "#3fa66a", "off": "#8a8a8a", "no headset": "#8a8a8a"}

    def __init__(self, on_quit, orb):
        import pystray
        from PIL import Image, ImageDraw
        self.state = None

        def picture(colour):
            im = Image.new("RGBA", (64, 64), (0, 0, 0, 0))
            d = ImageDraw.Draw(im)
            d.ellipse((2, 2, 62, 62), fill=colour)
            d.rounded_rectangle((25, 13, 39, 38), 7, fill="white")
            d.arc((18, 20, 46, 46), 0, 180, fill="white", width=4)
            d.line((32, 46, 32, 53), fill="white", width=4)
            return im
        self.pictures = {k: picture(c) for k, c in self.COLOURS.items()}

        def toggle(icon, item):
            orb.toggle()

        def toggle_orb(icon, item):
            orb.shown = not orb.shown
        self.icon = pystray.Icon("ClaudeVoice", self.pictures["off"], "Hamza: starting", pystray.Menu(
            pystray.MenuItem("Microphone off", toggle, checked=lambda i: orb.off, default=True),
            pystray.MenuItem("Show orb", toggle_orb, checked=lambda i: orb.shown),
            pystray.MenuItem("Quit Hamza", lambda icon, item: on_quit())))
        threading.Thread(target=self.icon.run, daemon=True).start()

    def show(self, state):
        if state != self.state:
            self.state = state
            self.icon.icon = self.pictures[state]
            self.icon.title = {"listening": 'Hamza: say "Hamza"', "talking": "Hamza: in conversation",
                               "off": "Hamza: microphone off",
                               "no headset": "Hamza: microphone not connected"}[state]


def supervise(io, tray, orb, talking, last_heard):
    """Open or close the microphone as needed, and recover it after sleep or a change of headset.
    Without a tray icon (the window), only the headset and the orb matter."""
    connected = wanted = None
    while True:
        rest = on_battery() and min(idle_seconds(), time.monotonic() - last_heard()) > 900
        try:
            wanted = io.wanted()
            want = bool(wanted) and not orb.off and not (tray and (locked() or rest))
            if io.active and want and (wanted[0], wanted[1][:1]) != (io.using[0], io.using[1][:1]):  # earphones came or went
                io.shut()
            if bool(wanted) != connected:
                connected = bool(wanted)
                if not wanted:
                    print("   (microphone not connected: waiting for it)", flush=True)
            if want != io.active:
                io.open() if want else io.shut()
            elif io.active and time.monotonic() - io.last_mic > 4:
                io.shut()
                io.open()
        except Exception as e:
            print(f"   (microphone not available: {e})", flush=True)
            time.sleep(2)
        if tray:
            tray.show("no headset" if not wanted else "off" if not io.active else "talking" if talking() else "listening")
        orb.changed.wait(0.7)
        orb.changed.clear()
