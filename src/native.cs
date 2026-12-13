// Native helpers shared by the PowerShell tools. Compiled to bin\VoiceNative.dll by setup.ps1.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace VA {
  public class WinInfo {
    public IntPtr Handle; public string Title; public string Class; public int Pid; public bool Minimized;
  }

  public static class Win {
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] static extern bool ShowWindowAsync(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out int v, int size);
    [DllImport("user32.dll")] public static extern bool LockWorkStation();
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();

    public static void DpiAware() { SetProcessDPIAware(); }

    public static WinInfo Info(IntPtr h) {
      var t = new StringBuilder(512); GetWindowText(h, t, 512);
      var c = new StringBuilder(256); GetClassName(h, c, 256);
      uint pid; GetWindowThreadProcessId(h, out pid);
      return new WinInfo { Handle = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid, Minimized = IsIconic(h) };
    }

    public static WinInfo[] List() {
      var r = new List<WinInfo>();
      EnumWindows(delegate(IntPtr h, IntPtr l) {
        if (!IsWindowVisible(h)) return true;
        int cloaked; DwmGetWindowAttribute(h, 14, out cloaked, 4);
        if (cloaked != 0) return true;
        var i = Info(h);
        if (i.Title.Length > 0 && i.Class != "Progman" && i.Class != "Shell_TrayWnd") r.Add(i);
        return true;
      }, IntPtr.Zero);
      return r.ToArray();
    }

    public static WinInfo Foreground() { return Info(GetForegroundWindow()); }
    public static void Show(IntPtr h, int cmd) { ShowWindowAsync(h, cmd); }
    public static void Close(IntPtr h) { PostMessage(h, 0x0010, IntPtr.Zero, IntPtr.Zero); }

    public static bool Focus(IntPtr h) {
      if (!IsWindow(h)) return false;
      if (IsIconic(h)) { ShowWindowAsync(h, 9); Thread.Sleep(200); }
      for (int i = 0; i < 4 && GetForegroundWindow() != h; i++) {
        uint pid, fg = GetWindowThreadProcessId(GetForegroundWindow(), out pid), me = GetCurrentThreadId();
        // Windows only lets a background process take focus right after input, hence the no-op key (0xFF).
        Keys.Raw(0xFF, false); Keys.Raw(0xFF, true);
        AttachThreadInput(me, fg, true);
        BringWindowToTop(h); SetForegroundWindow(h);
        AttachThreadInput(me, fg, false);
        Thread.Sleep(150);
      }
      return GetForegroundWindow() == h;
    }
  }

  public static class Keys {
    [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Explicit)] struct U { [FieldOffset(0)] public MOUSEINPUT m; [FieldOffset(0)] public KEYBDINPUT k; }
    [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public U u; }
    [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, INPUT[] i, int size);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);

    static void Send(INPUT i) {
      if (SendInput(1, new[] { i }, Marshal.SizeOf(typeof(INPUT))) != 1)
        throw new Exception("Windows blocked the input (the target may be running as administrator, or the PC is locked).");
    }
    public static void Raw(ushort vk, bool up) {
      bool ext = (vk >= 0x21 && vk <= 0x2E) || vk == 0x5B || (vk >= 0xAD && vk <= 0xB3);
      var i = new INPUT { type = 1 };
      i.u.k.vk = vk; i.u.k.flags = (up ? 2u : 0u) | (ext ? 1u : 0u);
      Send(i);
    }
    public static void Chord(ushort[] vks) {
      foreach (var v in vks) { Raw(v, false); Thread.Sleep(15); }
      for (int n = vks.Length - 1; n >= 0; n--) { Raw(vks[n], true); Thread.Sleep(10); }
    }
    public static void Type(string s) {
      foreach (char c in s.Replace("\r\n", "\n")) {
        if (c == '\n') { Chord(new ushort[] { 0x0D }); continue; }
        if (c == '\t') { Chord(new ushort[] { 0x09 }); continue; }
        for (int up = 0; up < 2; up++) {
          var i = new INPUT { type = 1 };
          i.u.k.scan = c; i.u.k.flags = 4u | (up == 1 ? 2u : 0u);
          Send(i);
        }
        Thread.Sleep(4);
      }
    }
    static void Mouse(uint flags, int data) {
      var i = new INPUT { type = 0 }; i.u.m.flags = flags; i.u.m.data = unchecked((uint)data); Send(i);
    }
    public static void Click(int x, int y, bool right, int count) {
      SetCursorPos(x, y); Thread.Sleep(60);
      for (int n = 0; n < count; n++) { Mouse(right ? 8u : 2u, 0); Thread.Sleep(30); Mouse(right ? 16u : 4u, 0); Thread.Sleep(60); }
    }
    public static void Move(int x, int y) { SetCursorPos(x, y); }
    public static void Scroll(int notches) { Mouse(0x0800, notches * 120); }
  }

  public static class Audio {
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumerator { }
    [Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceEnumerator { int NotImpl1(); [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IMMDevice d); }
    [Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDevice { [PreserveSig] int Activate(ref Guid iid, int ctx, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object o); }
    [Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioEndpointVolume {
      int a(); int b(); int c(); int d();
      int SetMasterVolumeLevelScalar(float v, ref Guid ctx);
      int e();
      int GetMasterVolumeLevelScalar(out float v);
      int f(); int g(); int h(); int i();
      int SetMute([MarshalAs(UnmanagedType.Bool)] bool m, ref Guid ctx);
      int GetMute([MarshalAs(UnmanagedType.Bool)] out bool m);
    }
    static IAudioEndpointVolume Ep() {
      IMMDevice d; object o; var iid = typeof(IAudioEndpointVolume).GUID;
      Marshal.ThrowExceptionForHR(((IMMDeviceEnumerator)new MMDeviceEnumerator()).GetDefaultAudioEndpoint(0, 1, out d));
      Marshal.ThrowExceptionForHR(d.Activate(ref iid, 23, IntPtr.Zero, out o));
      return (IAudioEndpointVolume)o;
    }
    public static int Volume {
      get { float v; Ep().GetMasterVolumeLevelScalar(out v); return (int)Math.Round(v * 100); }
      set { var g = Guid.Empty; Ep().SetMasterVolumeLevelScalar(Math.Max(0, Math.Min(100, value)) / 100f, ref g); }
    }
    public static bool Mute {
      get { bool m; Ep().GetMute(out m); return m; }
      set { var g = Guid.Empty; Ep().SetMute(value, ref g); }
    }
  }

  // Opens files in a Store app as if picked in Explorer, which also grants the app access to them.
  public static class StoreApp {
    [ComImport, Guid("45BA127D-10A8-46EA-8AB7-56EA9078943C")] class ActivationManager { }
    [ComImport, Guid("2e941141-7f97-4756-ba1d-9decde894a3d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IApplicationActivationManager {
      [PreserveSig] int ActivateApplication([MarshalAs(UnmanagedType.LPWStr)] string id, [MarshalAs(UnmanagedType.LPWStr)] string args, int opt, out uint pid);
      [PreserveSig] int ActivateForFile([MarshalAs(UnmanagedType.LPWStr)] string id, IntPtr items, [MarshalAs(UnmanagedType.LPWStr)] string verb, out uint pid);
    }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern int SHParseDisplayName(string name, IntPtr ctx, out IntPtr pidl, uint attrs, out uint got);
    [DllImport("shell32.dll")] static extern int SHCreateShellItemArrayFromIDLists(uint n, IntPtr[] pidls, out IntPtr items);

    public static void Open(string appId, string[] files) {
      var ids = new List<IntPtr>(); IntPtr items = IntPtr.Zero; uint x;
      try {
        foreach (var f in files) { IntPtr id; if (SHParseDisplayName(f, IntPtr.Zero, out id, 0, out x) == 0) ids.Add(id); }
        Marshal.ThrowExceptionForHR(SHCreateShellItemArrayFromIDLists((uint)ids.Count, ids.ToArray(), out items));
        Marshal.ThrowExceptionForHR(((IApplicationActivationManager)new ActivationManager()).ActivateForFile(appId, items, "open", out x));
      } finally {
        if (items != IntPtr.Zero) Marshal.Release(items);
        foreach (var id in ids) Marshal.FreeCoTaskMem(id);
      }
    }
  }
}
