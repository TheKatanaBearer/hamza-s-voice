"""Which microphone and speakers to use, read from the list Windows keeps of its sound devices."""
import re
import winreg

_AUDIO = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio"
_KIND, _BUS = "{a45c254e-df1c-4efd-8020-67d146a850e0},2", "{a45c254e-df1c-4efd-8020-67d146a850e0},24"
_DEVICE = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6"
# A phone that uses this PC as its headset also shows up as a Bluetooth microphone; it is not one to listen to.
_PHONE = re.compile(r"HF Audio|A2DP SNK", re.I)


_BUILT_IN = ("HDAUDIO", "INTELAUDIO", "SOUNDWIRE")


def _devices(flow):
    """[(kind, device, bus)] of the devices in use now, such as ("Headphones", "Quantum", "BTHENUM")."""
    found = []
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, rf"{_AUDIO}\{flow}") as root:
        for i in range(winreg.QueryInfoKey(root)[0]):
            try:
                with winreg.OpenKey(root, winreg.EnumKey(root, i)) as end:
                    if winreg.QueryValueEx(end, "DeviceState")[0] != 1:
                        continue  # disconnected, disabled or hidden
                    with winreg.OpenKey(end, "Properties") as p:
                        kind, bus, device = (str(winreg.QueryValueEx(p, k)[0]) for k in (_KIND, _BUS, _DEVICE))
            except OSError:
                continue
            if not _PHONE.search(device):
                found.append((kind, re.sub(r"\s*Hands-Free.*$", "", device, flags=re.I), bus.upper()))
    return found


def speakers(device=None):
    """Names to try for the sound: Bluetooth if connected (music quality before call quality), else the PC's own
    speakers. With a device, only that Bluetooth headset. Empty = leave it to Windows."""
    every = _devices("Render")
    bt = sorted((k == "Headset", f"{k} ({d}") for k, d, bus in every if bus.startswith("BTH") and device in (None, d))
    if bt or device:
        return tuple(name for _, name in bt)
    return tuple(f"{k} ({d}" for k, d, bus in every
                 if bus in _BUILT_IN and re.search("speaker|headphone", k, re.I) and "Display" not in d)


def choose(listen_on="auto", name=None):
    """(microphones, speakers) to use now, as Windows names them, or None if the microphone asked for is not there.

    "auto": both through the Bluetooth headset while one is connected, otherwise as "laptop".
    "laptop": the PC's own microphone, with the sound in the Bluetooth earphones when they are connected.
    "bluetooth": both through one Bluetooth headset, and nothing at all without it."""
    if listen_on == "auto":
        return (None if name else choose("bluetooth")) or choose("laptop", name)
    bluetooth = listen_on == "bluetooth"
    for kind, device, bus in _devices("Capture"):
        if name and name.lower() not in f"{kind} ({device})".lower():
            continue
        if bluetooth and bus.startswith("BTH") and (outs := speakers(device)):
            return (f"{kind} ({device}",), outs
        if not bluetooth and (name or bus in _BUILT_IN):
            return (f"{kind} ({device}",), speakers()
    return None


def index(sd, names, channels):
    """The sound library's number for the first of these devices that is ready. Never falls back to another one."""
    for name in names:
        for d in sd.query_devices():
            if d["hostapi"] == sd.default.hostapi and d[channels] > 0 and d["name"].startswith(name[:31]):
                return d["index"]
    if names:
        raise RuntimeError(f"{names[0]}) is not ready")
    return None
