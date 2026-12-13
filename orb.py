"""The orb: a small picture on the screen of what Hamza is doing, with the words it is hearing.

background.py starts it and sends one JSON line per change: [state, words, conversation time left 0..1, loudness].
It stays on top of other windows. A click on it switches Hamza off or on, which is sent back as the line "click".
It never takes the keyboard, and it is left out of screenshots. It closes when Hamza does.
"""
import ctypes
import json
import math
import os
import sys
import threading
import time
from ctypes import wintypes

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFont

#            colour 1         colour 2         size  label
LOOK = {
    "off":       ((120, 124, 132), (84, 88, 96), 0.58, ""),
    "asleep":    ((217, 119, 87), (150, 72, 60), 0.58, ""),
    "missed":    ((217, 119, 87), (150, 72, 60), 0.62, 'Asleep. Say "Hamza" first'),
    "faint":     ((226, 178, 74), (190, 110, 50), 0.62, "Too quiet to be sure that was you"),
    "listening": ((86, 204, 140), (30, 140, 130), 0.66, "Listening"),
    "hearing":   ((90, 190, 255), (50, 110, 235), 0.80, "Hearing you"),
    "thinking":  ((190, 130, 255), (104, 78, 230), 0.72, "Thinking"),
    "working":   ((255, 190, 92), (238, 116, 70), 0.72, "Working on it"),
    "asking":    ((255, 214, 102), (236, 150, 50), 0.72, "Waiting for a yes or no"),
    "speaking":  ((110, 232, 190), (44, 160, 220), 0.80, "Speaking"),
}
STILL = ("off", "asleep")  # drawn once, so waiting costs no processor time
CALM = ("listening", "asking", "missed", "faint")  # drawn less often
ORB, WIDTH, HEIGHT, GAP = 112, 470, 132, 10  # before display scaling


class Painter:
    def __init__(self, scale, side):
        self.scale, self.side = scale, side
        px = self.px = round(ORB * scale)
        y, x = np.mgrid[0:px, 0:px].astype(np.float32)
        c = (px - 1) / 2
        self.x, self.y = (x - c) / c, (y - c) / c
        self.r, self.angle = np.hypot(self.x, self.y), np.arctan2(self.y, self.x)
        font = lambda name, size: ImageFont.truetype(os.path.join(os.environ["WINDIR"], "Fonts", name), round(size * scale))
        self.small, self.big = font("seguisb.ttf", 12), font("segoeui.ttf", 15.5)
        self.size, self.loud = 0.58, 0.0
        self.c1, self.c2 = (np.array(c, np.float32) for c in LOOK["asleep"][:2])
        self.panel_key = self.panel = None

    def orb(self, state, left, level, t, ease, pointed):
        c1, c2, size, _ = LOOK[state]
        self.size += (size - self.size) * ease
        self.c1 += (np.array(c1, np.float32) - self.c1) * ease
        self.c2 += (np.array(c2, np.float32) - self.c2) * ease
        self.loud += (min(1.0, level * 9) ** 0.6 - self.loud) * 0.45
        speed = {"thinking": 2.6, "working": 2.6, "hearing": 1.5, "speaking": 1.6}.get(state, 0.6)
        wave = 0.0 if state in STILL else 0.020 + 0.040 * self.loud + (0.022 if speed > 2 else 0)
        a, s = self.angle, t * speed
        edge = 0.74 * self.size * (1 + 0.10 * self.loud + 0.02 * math.sin(t * 2)) * (
            1 + wave * (np.sin(3 * a + s * 1.7) + 0.6 * np.sin(5 * a - s * 2.3) + 0.5 * np.sin(2 * a + s)))
        soft = 2.2 / self.px
        body = np.clip((edge - self.r) / soft + 0.5, 0, 1)
        swirl = 0.5 + 0.5 * np.sin(2.6 * self.x / self.size * math.cos(s * 0.7) + 2.6 * self.y / self.size * math.sin(s * 0.7)
                                   + 1.4 * np.sin(2.2 * self.y / self.size + s))
        mix = swirl[..., None]
        colour = self.c1 * mix + self.c2 * (1 - mix)
        shine = np.exp(-((self.x + 0.26 * self.size) ** 2 + (self.y + 0.32 * self.size) ** 2) / (0.07 * self.size ** 2))
        colour = colour + (255 - colour) * (0.55 * shine)[..., None]
        glow = 0.42 * np.exp(-np.clip(self.r - edge, 0, None) / (0.10 * self.size)) * np.clip((1 - self.r) / 0.12, 0, 1)
        alpha = body * (0.90 if state in STILL else 0.97) + (1 - body) * glow
        if state == "listening" and left < 1:  # the ring runs out when the conversation does
            turn = ((a + math.pi / 2) % (2 * math.pi)) / (2 * math.pi)
            ring = np.clip(1.5 - np.abs(self.r - 0.70) * self.px / 2 / self.scale, 0, 1) * np.where(turn < left, 0.95, 0.15)
            colour = np.where((ring > alpha)[..., None], self.c1, colour)
            alpha = np.maximum(alpha, ring)
        if pointed or state == "off":  # a power sign: this is a switch
            thick, big = 1.6 * self.scale / (self.px / 2), 0.30 * self.size
            line = lambda away: np.clip((thick - away) / soft + 0.5, 0, 1)
            circle = line(np.abs(self.r - big)) * ~((np.abs(self.x) < 0.45 * big) & (self.y < 0))
            bar = line(np.hypot(self.x, np.maximum(0, np.abs(self.y + 0.75 * big) - 0.5 * big)))
            sign = np.maximum(circle, bar)[..., None]
            colour = colour * (1 - sign) + 255 * sign
        return np.dstack([np.clip(colour, 0, 255), alpha * 255])

    def words(self, state, text, pointed):
        """The label and the newest words, on a dark panel."""
        if (state, text, pointed) == self.panel_key:
            return self.panel
        self.panel_key, self.panel, s = (state, text, pointed), None, self.scale
        label = LOOK[state][3]
        if pointed:
            label = {"off": "Click to turn on", "asleep": 'Say "Hamza", or click to turn off'}.get(state, "Click to turn off")
        if not label:
            return None
        pad, room = 12 * s, (WIDTH - ORB - GAP - 24) * s
        lines = [""]
        for word in text.split():
            longer = f"{lines[-1]} {word}".strip()
            if self.big.getlength(longer) <= room or not lines[-1]:
                lines[-1] = longer
            else:
                lines.append(word)
        if len(lines) > 3:
            lines = ["… " + lines[-3], *lines[-2:]]
            while self.big.getlength(lines[0]) > room and " " in lines[0][2:]:
                lines[0] = "… " + lines[0][2:].split(" ", 1)[1]
        lines = [x for x in lines if x]
        w = max([self.small.getlength(label)] + [self.big.getlength(x) for x in lines]) + 2 * pad
        w, h = min(w, room + 2 * pad), (18 + 22 * len(lines)) * s + 2 * pad * 0.75
        size = math.ceil(w), math.ceil(h)
        shape = Image.new("L", (size[0] * 4, size[1] * 4))  # drawn large and shrunk, for smooth corners
        ImageDraw.Draw(shape).rounded_rectangle((0, 0, size[0] * 4 - 1, size[1] * 4 - 1), 48 * s, fill=232)
        im = Image.new("RGBA", size, (22, 23, 28, 0))
        im.putalpha(shape.resize(size, Image.Resampling.LANCZOS))
        d = ImageDraw.Draw(im)
        d.text((pad, pad * 0.7), label, font=self.small, fill=LOOK[state][0])
        for i, line in enumerate(lines):
            d.text((pad, pad * 0.7 + (18 + 22 * i) * s), line, font=self.big, fill=(244, 244, 247))
        self.panel = im
        return im

    def frame(self, state, text, left, level, t, pointed=False, ease=0.16):
        s = self.scale
        im = Image.new("RGBA", (round(WIDTH * s), round(HEIGHT * s)), (0, 0, 0, 0))
        orb_x = 0 if self.side == "left" else (im.width - self.px)
        im.paste(Image.fromarray(self.orb(state, left, level, t, ease, pointed).astype(np.uint8), "RGBA"), (orb_x, (im.height - self.px) // 2))
        panel = self.words(state, text, pointed)
        if panel:
            x = self.px + round(GAP * s) if self.side == "left" else im.width - self.px - round(GAP * s) - panel.width
            im.paste(panel, (x, (im.height - panel.height) // 2))
        return im

    def settled(self, state):
        return abs(self.size - LOOK[state][2]) < 0.005 and np.abs(self.c1 - LOOK[state][0]).max() < 2


class Window:
    """A see-through window that stays on top, drawn with real transparency. Clicks pass through it, except on the orb:
    that is covered by a second, invisible window which takes them."""

    def __init__(self, place, clicked):
        self.u, self.g, self.k = (ctypes.WinDLL(x, use_last_error=True) for x in ("user32", "gdi32", "kernel32"))
        u, g, H, P = self.u, self.g, wintypes.HANDLE, ctypes.c_void_p
        u.CreateWindowExW.restype = H
        u.CreateWindowExW.argtypes = [wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD, *[ctypes.c_int] * 4, H, H, H, P]
        u.GetDC.restype, u.GetDC.argtypes = H, [H]
        u.ReleaseDC.argtypes = [H, H]
        g.CreateCompatibleDC.restype, g.CreateCompatibleDC.argtypes = H, [H]
        g.CreateDIBSection.restype, g.CreateDIBSection.argtypes = H, [H, P, wintypes.UINT, P, H, wintypes.DWORD]
        g.SelectObject.restype, g.SelectObject.argtypes = H, [H, H]
        u.UpdateLayeredWindow.argtypes = [H, H, P, P, H, P, wintypes.DWORD, P, wintypes.DWORD]
        u.SetWindowPos.argtypes = [H, H, *[ctypes.c_int] * 4, wintypes.UINT]
        u.ShowWindow.argtypes = [H, ctypes.c_int]
        u.SetWindowDisplayAffinity.argtypes = [H, wintypes.DWORD]
        u.PeekMessageW.argtypes = [P, H, wintypes.UINT, wintypes.UINT, wintypes.UINT]
        u.DispatchMessageW.argtypes = [P]
        u.MsgWaitForMultipleObjects.argtypes = [wintypes.DWORD, P, wintypes.BOOL, wintypes.DWORD, wintypes.DWORD]
        u.LoadCursorW.restype, u.LoadCursorW.argtypes = H, [H, P]
        u.DefWindowProcW.restype = ctypes.c_ssize_t
        u.DefWindowProcW.argtypes = [H, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
        u.SetProcessDpiAwarenessContext.argtypes = [P]
        u.SetProcessDpiAwarenessContext(P(-4))
        self.scale, self.place = u.GetDpiForSystem() / 96, place
        self.w, self.h, self.px = (round(v * self.scale) for v in (WIDTH, HEIGHT, ORB))
        self.orb_x, self.orb_y = 0 if "left" in place else self.w - self.px, (self.h - self.px) // 2
        self.reach = 0.62 * self.px / 2  # how far from its centre the orb takes clicks
        self.corner = 0, 0

        Proc = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, H, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM)

        def proc(hwnd, msg, wp, lp):
            if msg == 0x202:  # left button released
                clicked()
                return 0
            if msg == 0x21:  # a click must not take the keyboard away from what the user is typing in
                return 3
            return u.DefWindowProcW(hwnd, msg, wp, lp)
        self.proc = Proc(proc)  # kept, or Python would free it

        class Class(ctypes.Structure):
            _fields_ = [("style", wintypes.UINT), ("proc", Proc), ("a", ctypes.c_int), ("b", ctypes.c_int), ("instance", H),
                        ("icon", H), ("cursor", H), ("brush", H), ("menu", wintypes.LPCWSTR), ("name", wintypes.LPCWSTR)]
        u.RegisterClassW(ctypes.byref(Class(0, self.proc, 0, 0, None, None, u.LoadCursorW(None, P(32649)), None, None, "HamzaOrb")))

        # layered, on top, not in the taskbar or Alt+Tab, never active; untitled, so no tool lists it
        style = 0x80000 | 0x8 | 0x80 | 0x8000000
        self.hwnd = u.CreateWindowExW(style | 0x20, "Static", "", 0x80000000, 0, 0, self.w, self.h, None, None, None, None)
        self.button = u.CreateWindowExW(style, "HamzaOrb", "", 0x80000000, 0, 0, self.px, self.px, None, None, None, None)
        if not self.hwnd or not self.button:
            raise ctypes.WinError(ctypes.get_last_error())
        for hwnd in (self.hwnd, self.button):
            u.SetWindowDisplayAffinity(hwnd, 0x11)  # Hamza looks at the screen; the orb is not part of it
        self.dc, self.pixels = self._surface(self.w, self.h)
        dc, pixels = self._surface(self.px, self.px)
        y, x = np.mgrid[0:self.px, 0:self.px] - (self.px - 1) / 2
        pixels[..., 3] = np.hypot(x, y) <= self.reach  # the faintest there is: cannot be seen, but takes clicks
        self._show(self.button, dc, self.px, self.px)
        self.keep_on_top()
        for hwnd in (self.hwnd, self.button):
            u.ShowWindow(hwnd, 4)

    def _surface(self, w, h):
        class Header(ctypes.Structure):
            _fields_ = [("size", wintypes.DWORD), ("w", wintypes.LONG), ("h", wintypes.LONG), ("planes", wintypes.WORD),
                        ("bits", wintypes.WORD), ("rest", wintypes.DWORD * 6)]
        screen, pixels = self.u.GetDC(None), ctypes.c_void_p()
        dc = self.g.CreateCompatibleDC(screen)
        head = Header(ctypes.sizeof(Header), w, -h, 1, 32)
        self.g.SelectObject(dc, self.g.CreateDIBSection(dc, ctypes.byref(head), 0, ctypes.byref(pixels), None, 0))
        self.u.ReleaseDC(None, screen)
        return dc, np.ctypeslib.as_array(ctypes.cast(pixels, ctypes.POINTER(ctypes.c_uint8)), (h, w, 4))

    def _show(self, hwnd, dc, w, h):
        size, zero, blend = wintypes.SIZE(w, h), wintypes.POINT(0, 0), (ctypes.c_ubyte * 4)(0, 0, 255, 1)
        self.u.UpdateLayeredWindow(hwnd, None, None, ctypes.byref(size), dc, ctypes.byref(zero), 0, blend, 2)

    def keep_on_top(self):
        area = wintypes.RECT()
        self.u.SystemParametersInfoW(0x30, 0, ctypes.byref(area), 0)  # the screen without the taskbar
        m = round(8 * self.scale)
        x = (area.left + m if "left" in self.place else area.right - self.w - m if "right" in self.place
             else (area.left + area.right - self.w) // 2)
        y = area.top + m if "top" in self.place else area.bottom - self.h - m
        self.corner = x + self.orb_x, y + self.orb_y
        self.u.SetWindowPos(self.hwnd, wintypes.HANDLE(-1), x, y, 0, 0, 0x1 | 0x10)
        self.u.SetWindowPos(self.button, wintypes.HANDLE(-1), *self.corner, 0, 0, 0x1 | 0x10)

    def pointed_at(self):
        p = wintypes.POINT()
        self.u.GetCursorPos(ctypes.byref(p))
        return math.hypot(p.x - self.corner[0] - self.px / 2, p.y - self.corner[1] - self.px / 2) <= self.reach

    def draw(self, image):
        r, g, b, a = image.split()
        r, g, b = (ImageChops.multiply(c, a) for c in (r, g, b))  # Windows wants the colours already multiplied
        self.pixels[:] = np.asarray(Image.merge("RGBA", (b, g, r, a)))
        self._show(self.hwnd, self.dc, self.w, self.h)

    def pump(self, seconds=0.0):
        """Handle clicks, waiting up to this long for one."""
        if seconds:
            self.u.MsgWaitForMultipleObjects(0, None, False, round(seconds * 1000), 0x4FF)
        msg = wintypes.MSG()
        while self.u.PeekMessageW(ctypes.byref(msg), None, 0, 0, 1):
            self.u.DispatchMessageW(ctypes.byref(msg))


def main():
    place = sys.argv[1] if len(sys.argv) > 1 else "bottom-right"
    now, news = ["asleep", "", 0, 0], threading.Event()

    def listen():
        for line in sys.stdin.buffer:
            try:
                now[:] = json.loads(line)
                news.set()
            except ValueError:
                pass
        os._exit(0)  # Hamza has closed
    threading.Thread(target=listen, daemon=True).start()
    window = Window(place, lambda: print("click", flush=True))
    painter = Painter(window.scale, "left" if "left" in place else "right")
    began, checked = time.monotonic(), 0.0
    while True:
        t = time.monotonic()
        state, text, left, level = now
        if state not in LOOK:
            state = "listening"
        news.clear()
        pointed = window.pointed_at()
        window.draw(painter.frame(state, text, left, level, t - began, pointed))
        if t - checked > 2:
            window.keep_on_top()
            checked = t
        window.pump()
        if state in STILL and painter.settled(state):
            while not news.is_set() and window.pointed_at() == pointed and time.monotonic() - t < 2:
                window.pump(0.1)
        else:
            calm = state in CALM and painter.settled(state)
            time.sleep(max(0.005, (1 / 12 if calm else 1 / 24) - (time.monotonic() - t)))


if __name__ == "__main__":
    main()
