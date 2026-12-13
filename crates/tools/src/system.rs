//! System controls.
use crate::{Args, gate::confirm};
use anyhow::{Context, Result, bail};
use common::NO_WINDOW;
use common::disp::{i, wmi};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS, SetSuspendState};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::HSTRING;

const USAGE: &str = "usage: volume|brightness [0-100|+10|-10] | mute | unmute | wifi | bluetooth | battery | usage | time | lock | sleep | shutdown | restart | cancel-shutdown";
const GB: f64 = 1073741824.0;

/// "40", "+10" or "-10"
fn step(value: &str, current: i32) -> Result<i32> {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        bail!("Give a number from 0 to 100, or +10 / -10.");
    }
    let n: i32 = value.parse()?;
    Ok(if digits.len() < value.len() { current + n } else { n }.clamp(0, 100))
}

struct Speaker(IAudioEndpointVolume);
impl Speaker {
    fn new() -> Result<Speaker> {
        common::disp::init();
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let d = all.GetDefaultAudioEndpoint(eRender, eMultimedia).context("No speakers found.")?;
            Ok(Speaker(d.Activate(CLSCTX_ALL, None)?))
        }
    }
    fn volume(&self) -> Result<i32> {
        Ok((unsafe { self.0.GetMasterVolumeLevelScalar()? } * 100.0).round() as i32)
    }
    fn set_volume(&self, n: i32) -> Result<()> {
        Ok(unsafe { self.0.SetMasterVolumeLevelScalar(n as f32 / 100.0, std::ptr::null())? })
    }
    fn muted(&self) -> Result<bool> {
        Ok(unsafe { self.0.GetMute()? }.as_bool())
    }
    fn set_muted(&self, m: bool) -> Result<()> {
        Ok(unsafe { self.0.SetMute(m, std::ptr::null())? })
    }
}

fn wifi() -> Result<String> {
    const WIRELESS: f64 = 9.0;
    let net = r"root\StandardCimv2";
    let cards = wmi(net, "SELECT * FROM MSFT_NetAdapter WHERE ConnectorPresent = TRUE")?;
    let wireless = |c: &&common::disp::Disp| {
        let name = c.text("Name").to_lowercase();
        c.num("NdisPhysicalMedium") == Some(WIRELESS) || name.contains("wi-fi") || name.contains("wifi")
    };
    let Some(card) = cards.iter().find(wireless) else { return Ok("No Wi-Fi adapter found.".into()) };
    let index = card.num("InterfaceIndex").unwrap_or(0.0) as i32;
    let profile = wmi(net, &format!("SELECT * FROM MSFT_NetConnectionProfile WHERE InterfaceIndex = {index}")).unwrap_or_default();
    let Some(p) = profile.first() else { return Ok("Wi-Fi status: not connected.".into()) };
    let internet = match p.num("IPv4Connectivity").unwrap_or(0.0) as i32 {
        4 => "Internet",
        3 => "LocalNetwork",
        2 => "Subnet",
        1 => "NoTraffic",
        _ => "Disconnected",
    };
    let speed = card.num("ReceiveLinkSpeed").or(card.num("Speed")).unwrap_or(0.0) / 1e6;
    Ok(format!("Wi-Fi is connected to {} at {speed:.0} Mbps, internet: {internet}.", p.text("Name")))
}

fn battery() -> Result<String> {
    let mut b = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut b)? };
    if b.BatteryFlag & 128 != 0 || b.BatteryLifePercent > 100 {
        return Ok("No battery found.".into());
    }
    let plugged = b.ACLineStatus == 1;
    let left = if !plugged && b.BatteryLifeTime != u32::MAX {
        format!(", about {:.1} hours left", b.BatteryLifeTime as f64 / 3600.0)
    } else {
        String::new()
    };
    let how = if plugged { "plugged in" } else { "on battery" };
    Ok(format!("Battery is at {} percent, {how}{left}.", b.BatteryLifePercent))
}

/// Processor time since the PC started, as (idle, all).
fn processor_time() -> Result<(f64, f64)> {
    let (mut idle, mut kernel, mut user) = Default::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user))? };
    let n = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64;
    Ok((n(idle), n(kernel) + n(user))) // the kernel's time includes the idle time
}

fn usage() -> Result<()> {
    let before = processor_time()?;
    std::thread::sleep(std::time::Duration::from_millis(500));
    let after = processor_time()?;
    let busy = 100.0 * (1.0 - (after.0 - before.0) / (after.1 - before.1).max(1.0));
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m)? };
    let (used, total) = ((m.ullTotalPhys - m.ullAvailPhys) as f64 / GB, m.ullTotalPhys as f64 / GB);
    println!("CPU {busy:.0} percent. RAM {used:.1} of {total:.1} GB used.");
    let drives = unsafe { GetLogicalDrives() };
    for d in (0..26u8).filter(|n| drives & (1 << n) != 0).map(|n| format!(r"{}:\", (b'A' + n) as char)) {
        let (path, mut free, mut size) = (HSTRING::from(d.as_str()), 0, 0);
        let fixed = unsafe { GetDriveTypeW(&path) } == 3;
        if fixed && unsafe { GetDiskFreeSpaceExW(&path, None, Some(&mut size), Some(&mut free)) }.is_ok() {
            println!("Drive {} {:.1} GB free of {:.0} GB.", &d[..2], free as f64 / GB, size as f64 / GB);
        }
    }
    let mut by_name: HashMap<String, f64> = HashMap::new();
    for p in wmi(r"root\cimv2", "SELECT Name, WorkingSetSize FROM Win32_Process")? {
        let name = p.text("Name");
        *by_name.entry(name.strip_suffix(".exe").unwrap_or(&name).to_string()).or_default() +=
            p.num("WorkingSetSize").unwrap_or(0.0);
    }
    let mut top: Vec<_> = by_name.into_iter().collect();
    top.sort_by(|a, b| b.1.total_cmp(&a.1));
    let top: Vec<_> = top.iter().take(5).map(|(n, m)| format!("{n} {:.1} GB", m / GB)).collect();
    println!("Most memory: {}", top.join(", "));
    Ok(())
}

fn shutdown(args: &[&str]) -> Result<()> {
    let r = Command::new("shutdown.exe").args(args).creation_flags(NO_WINDOW).output()?;
    if !r.status.success() {
        bail!("{}", String::from_utf8_lossy(&r.stderr).trim());
    }
    Ok(())
}

pub fn run(a: &Args) -> Result<()> {
    let (action, value) = (a.action(), a.at(1));
    match action {
        "volume" => {
            let s = Speaker::new()?;
            if !value.is_empty() {
                let n = step(value, s.volume()?)?;
                s.set_volume(n)?;
                if n > 0 {
                    s.set_muted(false)?;
                }
            }
            println!("Volume is {} percent{}.", s.volume()?, if s.muted()? { ", muted" } else { "" });
        }
        "mute" => {
            Speaker::new()?.set_muted(true)?;
            println!("Muted.");
        }
        "unmute" => {
            let s = Speaker::new()?;
            s.set_muted(false)?;
            println!("Unmuted, volume {} percent.", s.volume()?);
        }
        "brightness" => {
            let none = "This screen's brightness cannot be changed from Windows.";
            let now = wmi(r"root\wmi", "SELECT * FROM WmiMonitorBrightness").context(none)?;
            let mut n = now.first().and_then(|m| m.num("CurrentBrightness")).context(none)? as i32;
            if !value.is_empty() {
                n = step(value, n)?;
                for m in wmi(r"root\wmi", "SELECT * FROM WmiMonitorBrightnessMethods")? {
                    m.call("WmiSetBrightness", &[i(0), i(n)])?;
                }
            }
            println!("Brightness is {n} percent.");
        }
        "wifi" => println!("{}", wifi()?),
        "bluetooth" => {
            let radios = Radio::GetRadiosAsync()?.join()?;
            let state = radios.into_iter().find(|r| r.Kind() == Ok(RadioKind::Bluetooth)).map(|r| r.State());
            match state {
                Some(s) => println!("Bluetooth is {}.", if s? == RadioState::On { "on" } else { "off" }),
                None => println!("No Bluetooth radio found."),
            }
        }
        "battery" => println!("{}", battery()?),
        "usage" => usage()?,
        "time" => println!("{}", chrono::Local::now().format("%A, %-d %B %Y, %H:%M")),
        "lock" => {
            unsafe { LockWorkStation()? };
            println!("Locked.");
        }
        "sleep" => {
            println!("Going to sleep.");
            if !unsafe { SetSuspendState(false, false, false) } {
                bail!("Windows would not go to sleep.");
            }
        }
        "shutdown" | "restart" => {
            let (what, flag) = if action == "shutdown" { ("Shut down", "/s") } else { ("Restart", "/r") };
            confirm(&format!("{what} the PC. Unsaved work may be lost."), "system", a.exact(2))?;
            shutdown(&[flag, "/t", "15"])?;
            println!("The PC will {action} in 15 seconds. Say cancel shutdown to stop it.");
        }
        "cancel-shutdown" => {
            shutdown(&["/a"])?;
            println!("Shutdown cancelled.");
        }
        _ => println!("{USAGE}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steps() {
        for (given, want) in [("40", 40), ("+10", 60), ("-10", 40), ("-99", 0), ("150", 100)] {
            assert_eq!(step(given, 50).unwrap(), want, "{given}");
        }
        for bad in ["", "+", "a lot", "5.5"] {
            assert!(step(bad, 50).is_err(), "{bad}");
        }
    }
}
