//! Which microphone and speakers to use, read from the list Windows keeps of its sound devices, and the streams to them.
use anyhow::{Context, Result, anyhow, bail};
use fancy_regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, mpsc};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CreateEventW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, WaitForSingleObject,
};
use windows::core::{HSTRING, w};
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

// ---- choosing ----
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// Such as "Headphones".
    pub kind: String,
    /// Such as "Quantum".
    pub device: String,
    /// How it is connected, such as "BTHENUM".
    bus: String,
    id: String,
}
impl Device {
    pub fn name(&self) -> String {
        format!("{} ({})", self.kind, self.device)
    }
    fn bluetooth(&self) -> bool {
        self.bus.starts_with("BTH")
    }
    fn built_in(&self) -> bool {
        matches!(self.bus.as_str(), "HDAUDIO" | "INTELAUDIO" | "SOUNDWIRE")
    }
}

/// The devices to use: one microphone, and the speakers to try in this order. No speakers = leave it to Windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Using {
    pub mic: Device,
    pub speakers: Vec<Device>,
}
impl Using {
    /// Is this still the same choice?
    pub fn same(&self, other: &Using) -> bool {
        self.mic.id == other.mic.id && self.speakers.first().map(|s| &s.id) == other.speakers.first().map(|s| &s.id)
    }
}

/// The devices in use now.
fn devices(capture: bool) -> Vec<Device> {
    const KIND: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
    const BUS: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},24";
    const DEVICE: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
    // A phone that uses this PC as its headset also shows up as a Bluetooth microphone; it is not one to listen to.
    static PHONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)HF Audio|A2DP SNK").unwrap());
    static CALLS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s*Hands-Free.*$").unwrap());
    let (flow, prefix) = if capture { ("Capture", "{0.0.1.00000000}") } else { ("Render", "{0.0.0.00000000}") };
    let path = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\{flow}");
    let Ok(root) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path) else { return vec![] };
    let read = |guid: &str| -> Option<Device> {
        let end = root.open_subkey(guid).ok()?;
        if end.get_value::<u32, _>("DeviceState").ok()? != 1 {
            return None; // disconnected, disabled or hidden
        }
        let p = end.open_subkey("Properties").ok()?;
        let text = |k: &str| p.get_value::<String, _>(k).ok();
        let device = text(DEVICE)?;
        if PHONE.is_match(&device).unwrap_or(false) {
            return None;
        }
        Some(Device {
            kind: text(KIND)?,
            device: CALLS.replace(&device, "").into_owned(),
            bus: text(BUS)?.to_uppercase(),
            id: format!("{prefix}.{guid}"),
        })
    };
    root.enum_keys().flatten().filter_map(|g| read(&g)).collect()
}

/// Bluetooth if connected (music quality before call quality), else the PC's own speakers.
/// With a headset's name, only that Bluetooth headset.
fn pick_speakers(every: &[Device], headset: Option<&str>) -> Vec<Device> {
    let mut bt: Vec<Device> =
        every.iter().filter(|d| d.bluetooth() && headset.is_none_or(|h| h == d.device)).cloned().collect();
    bt.sort_by_key(|d| (d.kind == "Headset", d.name()));
    if !bt.is_empty() || headset.is_some() {
        return bt;
    }
    let own = |d: &&Device| {
        let k = d.kind.to_lowercase();
        d.built_in() && (k.contains("speaker") || k.contains("headphone")) && !d.device.contains("Display")
    };
    every.iter().filter(own).cloned().collect()
}
pub fn speakers() -> Vec<Device> {
    pick_speakers(&devices(false), None)
}

/// What to use now, or None if the microphone asked for is not there.
///
/// "auto": both through the Bluetooth headset while one is connected, otherwise as "laptop".
/// "laptop": the PC's own microphone, with the sound in the Bluetooth earphones when they are connected.
/// "bluetooth": both through one Bluetooth headset, and nothing at all without it.
pub fn choose(listen_on: &str, name: Option<&str>) -> Option<Using> {
    pick(&devices(true), &devices(false), listen_on, name.filter(|n| !n.is_empty()))
}
fn pick(mics: &[Device], outs: &[Device], listen_on: &str, name: Option<&str>) -> Option<Using> {
    if listen_on == "auto" {
        let both = if name.is_none() { pick(mics, outs, "bluetooth", None) } else { None };
        return both.or_else(|| pick(mics, outs, "laptop", name));
    }
    for mic in mics {
        if name.is_some_and(|n| !mic.name().to_lowercase().contains(&n.to_lowercase())) {
            continue;
        }
        if listen_on == "bluetooth" {
            let speakers = pick_speakers(outs, Some(&mic.device));
            if mic.bluetooth() && !speakers.is_empty() {
                return Some(Using { mic: mic.clone(), speakers });
            }
        } else if name.is_some() || mic.built_in() {
            return Some(Using { mic: mic.clone(), speakers: pick_speakers(outs, None) });
        }
    }
    None
}

// ---- streams ----
/// A running connection to a microphone or speakers. Dropping it closes it.
pub struct Stream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Seconds between the program and the sound.
    pub latency: f64,
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Play what `fill` writes into blocks of this many samples, mono.
pub fn play(
    to: Option<&Device>,
    rate: usize,
    block: usize,
    mut fill: impl FnMut(&mut [f32]) + Send + 'static,
    lost: impl FnOnce() + Send + 'static,
) -> Result<Stream> {
    start(to, eRender, rate, 600_000, lost, move |client, stop, event| unsafe {
        let (size, out) = (client.GetBufferSize()?, client.GetService::<IAudioRenderClient>()?);
        let mut ready: Vec<f32> = vec![];
        while !stop.load(Relaxed) {
            let room = (size - client.GetCurrentPadding()?) as usize;
            if room > 0 {
                while ready.len() < room {
                    let n = ready.len();
                    ready.resize(n + block, 0.0);
                    fill(&mut ready[n..]);
                }
                let p = out.GetBuffer(room as u32)? as *mut f32;
                std::ptr::copy_nonoverlapping(ready.as_ptr(), p, room);
                out.ReleaseBuffer(room as u32, 0)?;
                ready.drain(..room);
            }
            wait(event)?;
        }
        Ok(())
    })
}

/// Hand what the microphone hears to `take`, mono, in pieces of whatever size arrives.
pub fn record(
    from: &Device,
    rate: usize,
    mut take: impl FnMut(&[f32]) + Send + 'static,
    lost: impl FnOnce() + Send + 'static,
) -> Result<Stream> {
    start(Some(from), eCapture, rate, 1_000_000, lost, move |client, stop, event| unsafe {
        let input: IAudioCaptureClient = client.GetService()?;
        while !stop.load(Relaxed) {
            wait(event)?;
            while input.GetNextPacketSize()? > 0 {
                let (mut data, mut n, mut flags) = (std::ptr::null_mut(), 0, 0);
                input.GetBuffer(&mut data, &mut n, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    take(&vec![0.0; n as usize]);
                } else {
                    take(std::slice::from_raw_parts(data as *const f32, n as usize));
                }
                input.ReleaseBuffer(n)?;
            }
        }
        Ok(())
    })
}

unsafe fn wait(event: HANDLE) -> Result<()> {
    if unsafe { WaitForSingleObject(event, 2000) } != WAIT_OBJECT_0 {
        bail!("the sound device stopped answering");
    }
    Ok(())
}

fn connect(device: Option<&Device>, flow: EDataFlow, rate: usize, buffer: i64, event: HANDLE) -> Result<(IAudioClient, f64)> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let end = match device {
            Some(d) => all.GetDevice(&HSTRING::from(d.id.as_str())),
            None => all.GetDefaultAudioEndpoint(flow, eConsole),
        };
        let name = device.map_or("the default device".into(), Device::name);
        let client: IAudioClient =
            end.and_then(|e| e.Activate(CLSCTX_ALL, None)).with_context(|| format!("{name} is not ready"))?;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // floating point
            nChannels: 1,
            nSamplesPerSec: rate as u32,
            nAvgBytesPerSec: rate as u32 * 4,
            nBlockAlign: 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // Windows converts between this and whatever the device wants
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, buffer, 0, &format, None)
            .with_context(|| format!("{name} is not ready"))?;
        client.SetEventHandle(event)?;
        let held = if flow == eRender { client.GetBufferSize()? as f64 / rate as f64 } else { 0.01 };
        Ok((client.clone(), client.GetStreamLatency()? as f64 / 1e7 + held))
    }
}

/// Run `work` on its own thread while the device works. `lost` is called if the device goes away.
fn start(
    device: Option<&Device>,
    flow: EDataFlow,
    rate: usize,
    buffer: i64,
    lost: impl FnOnce() + Send + 'static,
    work: impl FnOnce(&IAudioClient, &AtomicBool, HANDLE) -> Result<()> + Send + 'static,
) -> Result<Stream> {
    let stop = Arc::new(AtomicBool::new(false));
    let (stopped, device) = (stop.clone(), device.cloned());
    let (tell, ready) = mpsc::channel();
    let thread = std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut task = 0;
        if AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task).is_err() {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        }
        let Ok(event) = CreateEventW(None, false, false, None) else { return };
        match connect(device.as_ref(), flow, rate, buffer, event).and_then(|(c, l)| Ok((c.Start().map(|_| c)?, l))) {
            Err(e) => drop(tell.send(Err(e))),
            Ok((client, latency)) => {
                let _ = tell.send(Ok(latency));
                if work(&client, &stopped, event).is_err() && !stopped.load(Relaxed) {
                    lost();
                }
                let _ = client.Stop();
            }
        }
        let _ = CloseHandle(event);
    });
    let latency = ready.recv().map_err(|_| anyhow!("the sound device did not start"))??;
    Ok(Stream { stop, thread: Some(thread), latency })
}

/// Play this to the end, as reminders do.
pub fn play_all(to: &[Device], rate: usize, audio: Vec<f32>) -> Result<()> {
    let (tell, done) = mpsc::channel::<()>();
    let audio = Arc::new(audio);
    let open = |d: Option<&Device>| {
        let (audio, tell, failed) = (audio.clone(), tell.clone(), tell.clone());
        let mut at = 0;
        let fill = move |b: &mut [f32]| {
            let n = b.len().min(audio.len() - at);
            b[..n].copy_from_slice(&audio[at..at + n]);
            at += n;
            if n == 0 {
                let _ = tell.send(());
            }
        };
        play(d, rate, rate / 100, fill, move || {
            let _ = failed.send(());
        })
    };
    let stream = to.iter().find_map(|d| open(Some(d)).ok()).map_or_else(|| open(None), Ok)?;
    let _ = done.recv();
    std::thread::sleep(std::time::Duration::from_secs_f64(stream.latency));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(kind: &str, device: &str, bus: &str) -> Device {
        Device { kind: kind.into(), device: device.into(), bus: bus.into(), id: format!("{kind}/{device}") }
    }
    #[test]
    fn which_devices() {
        let mic = d("Microphone Array", "Realtek", "INTELAUDIO");
        let usb = d("Microphone", "Webcam", "USB");
        let buds_mic = d("Headset", "Buds", "BTHHFENUM");
        let own = d("Speakers", "Realtek", "INTELAUDIO");
        let tv = d("Speakers", "Intel Display Audio", "INTELAUDIO");
        let (call, music) = (d("Headset", "Buds", "BTHHFENUM"), d("Headphones", "Buds", "BTHENUM"));
        let (mics, outs) = (vec![usb.clone(), buds_mic.clone(), mic.clone()], vec![tv.clone(), own.clone(), call, music.clone()]);

        let x = pick(&mics, &outs, "auto", None).unwrap();
        assert_eq!((&x.mic, &x.speakers[0]), (&buds_mic, &music));
        let x = pick(&mics, &outs, "laptop", None).unwrap();
        assert_eq!((&x.mic, &x.speakers[0]), (&mic, &music));
        let x = pick(&mics[..1], &outs[..2], "laptop", Some("webcam")).unwrap();
        assert_eq!((x.mic, x.speakers), (usb, vec![own.clone()]));
        let no_buds = [mic.clone()];
        assert!(pick(&no_buds, &outs[..2], "bluetooth", None).is_none());
        assert_eq!(pick(&no_buds, &outs[..2], "auto", None).unwrap().speakers, [own]);
        assert!(pick(&no_buds, &[], "laptop", None).unwrap().speakers.is_empty());
    }
}
