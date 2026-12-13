//! Pictures from the webcam, through Windows' Media Foundation. They are only ever kept in memory, one at a time.
use anyhow::{Context, Result, anyhow, bail};
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::core::{GUID, HSTRING, PWSTR};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// One picture, the top row first, as in a mirror: the user's right hand is on the right.
#[derive(Default)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    /// Blue, green, red, unused.
    pub pixels: Vec<[u8; 4]>,
}

pub struct Camera {
    pub name: String,
    reader: IMFSourceReader,
    source: Option<IMFMediaSource>,
    size: (usize, usize),
    /// Bytes from one row to the next; negative when the bottom row comes first.
    stride: i32,
}

fn start() -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        Ok(MFStartup(MF_VERSION, MFSTARTUP_FULL)?)
    }
}
fn attributes(n: u32) -> Result<IMFAttributes> {
    let mut a = None;
    unsafe { MFCreateAttributes(&mut a, n)? };
    a.context("no attributes")
}
/// Two numbers that Media Foundation keeps in one, such as width and height.
fn pair(t: &IMFMediaType, key: &GUID) -> (u32, u32) {
    let v = unsafe { t.GetUINT64(key) }.unwrap_or(0);
    ((v >> 32) as u32, v as u32)
}

/// The cameras, with those that are really a phone or a program last: they show a still picture when not in use.
fn devices() -> Result<Vec<(String, IMFActivate)>> {
    let mut found = vec![];
    unsafe {
        let a = attributes(1)?;
        a.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        MFEnumDeviceSources(&a, &mut list, &mut n)?;
        for i in 0..n as usize {
            let Some(device) = (*list.add(i)).take() else { continue };
            let (mut text, mut long) = (PWSTR::null(), 0);
            let mut name = String::new();
            if device.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut text, &mut long).is_ok() {
                name = text.to_string().unwrap_or_default();
                CoTaskMemFree(Some(text.0 as *const c_void));
            }
            found.push((name, device));
        }
        CoTaskMemFree(Some(list as *const c_void));
    }
    found.sort_by_key(|(name, _)| {
        let name = name.to_lowercase();
        ["iriun", "virtual", "droidcam", "epoccam", "ivcam"].iter().any(|w| name.contains(w))
    });
    Ok(found)
}
pub fn names() -> Result<Vec<String>> {
    start()?;
    Ok(devices()?.into_iter().map(|(name, _)| name).collect())
}

impl Camera {
    /// The camera with this in its name, or the first that works.
    pub fn open(wanted: Option<&str>) -> Result<Camera> {
        start()?;
        let mut problem = anyhow!("no camera found");
        for (name, device) in devices()? {
            if wanted.is_some_and(|w| !name.to_lowercase().contains(&w.to_lowercase())) {
                continue;
            }
            let opened = || -> Result<Camera> {
                let source: IMFMediaSource = unsafe { device.ActivateObject()? };
                let reader = match unsafe { MFCreateSourceReaderFromMediaSource(&source, &converting()?) } {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = unsafe { source.Shutdown() };
                        return Err(e.into());
                    }
                };
                // from here on, dropping it closes the camera
                let mut c = Camera { name: name.clone(), reader, source: Some(source), size: (0, 0), stride: 0 };
                c.choose_format()?;
                c.ask_for_plain_pixels()?;
                Ok(c)
            };
            match opened() {
                Ok(c) => return Ok(c),
                Err(e) => problem = e.context(name),
            }
        }
        Err(problem)
    }
    /// A video file in place of the camera, for testing.
    pub fn file(path: &Path) -> Result<Camera> {
        start()?;
        let reader = unsafe { MFCreateSourceReaderFromURL(&HSTRING::from(path), &converting()?)? };
        let mut c = Camera { name: path.display().to_string(), reader, source: None, size: (0, 0), stride: 0 };
        c.ask_for_plain_pixels()?;
        Ok(c)
    }

    /// About 640 by 480 is plenty to find hands in, and quick to handle.
    fn choose_format(&mut self) -> Result<()> {
        let mut best: Option<(i64, IMFMediaType)> = None;
        for i in 0.. {
            let Ok(t) = (unsafe { self.reader.GetNativeMediaType(VIDEO, i) }) else { break };
            let ((w, h), (pictures, seconds)) = (pair(&t, &MF_MT_FRAME_SIZE), pair(&t, &MF_MT_FRAME_RATE));
            let slow = pictures < 24 * seconds.max(1);
            let cost = (w as i64 * h as i64 - 640 * 480).abs() + if slow { 10_000_000 } else { 0 };
            if best.as_ref().is_none_or(|(c, _)| cost < *c) {
                best = Some((cost, t));
            }
        }
        let (_, t) = best.context("the camera offers no pictures")?;
        Ok(unsafe { self.reader.SetCurrentMediaType(VIDEO, None, &t)? })
    }
    /// Let Windows convert whatever the camera sends.
    fn ask_for_plain_pixels(&mut self) -> Result<()> {
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            self.reader.SetCurrentMediaType(VIDEO, None, &t)?;
        }
        self.read_format()
    }
    fn read_format(&mut self) -> Result<()> {
        let t = unsafe { self.reader.GetCurrentMediaType(VIDEO)? };
        let (w, h) = pair(&t, &MF_MT_FRAME_SIZE);
        self.size = (w as usize, h as usize);
        self.stride = unsafe { t.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map_or(w as i32 * 4, |s| s as i32);
        if w == 0 || h == 0 || self.stride.unsigned_abs() < w * 4 {
            bail!("the camera sends pictures of {w} by {h}, stride {}", self.stride);
        }
        Ok(())
    }
    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// Wait for the next picture. False: there are no more (a file has ended).
    pub fn read(&mut self, into: &mut Frame) -> Result<bool> {
        loop {
            let (mut flags, mut sample) = (0u32, None);
            unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))? };
            let has = |f: MF_SOURCE_READER_FLAG| flags & f.0 as u32 != 0;
            if has(MF_SOURCE_READERF_ERROR) {
                bail!("the camera stopped");
            }
            if has(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) {
                self.read_format()?;
            }
            if let Some(sample) = sample {
                self.copy(&sample, into)?;
                return Ok(true);
            }
            if has(MF_SOURCE_READERF_ENDOFSTREAM) {
                if self.source.is_some() {
                    bail!("the camera stopped");
                }
                return Ok(false);
            }
        }
    }
    fn copy(&self, sample: &IMFSample, into: &mut Frame) -> Result<()> {
        let ((w, h), stride) = (self.size, self.stride.unsigned_abs() as usize);
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut long) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut long))?;
            let enough = long as usize >= stride * (h - 1) + w * 4;
            if enough {
                (into.w, into.h) = (w, h);
                into.pixels.resize(w * h, [0; 4]);
                let bytes = std::slice::from_raw_parts(data, long as usize);
                for (y, row) in into.pixels.chunks_exact_mut(w).enumerate() {
                    let from = if self.stride < 0 { h - 1 - y } else { y } * stride;
                    // the other way round, like a mirror
                    for (to, p) in row.iter_mut().rev().zip(bytes[from..from + w * 4].chunks_exact(4)) {
                        to.copy_from_slice(p);
                    }
                }
            }
            buffer.Unlock()?;
            if !enough {
                bail!("the camera sent half a picture");
            }
        }
        Ok(())
    }
}
impl Drop for Camera {
    fn drop(&mut self) {
        if let Some(s) = &self.source {
            let _ = unsafe { s.Shutdown() }; // the camera's light goes out
        }
    }
}
fn converting() -> Result<IMFAttributes> {
    let a = attributes(1)?;
    unsafe { a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)? };
    Ok(a)
}

#[cfg(test)]
mod tests {
    /// Lists this PC's cameras without opening any: `cargo test --release -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn which_cameras() {
        println!("cameras: {:?}", super::names().unwrap());
    }
}
