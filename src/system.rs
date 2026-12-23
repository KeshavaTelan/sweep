//! Everything that talks to Windows: elevation, services, startup apps, live stats.
use crate::clean::Tally;
use std::{
    collections::HashMap,
    ffi::OsStr,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Output},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use sysinfo::{Disks, ProcessRefreshKind, ProcessesToUpdate, System};
use windows_sys::Win32::UI::Shell::*;
use winreg::{HKCU, HKLM, RegKey, RegValue, enums::*};

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// Full path, so a planted exe elsewhere on PATH is never run, least of all elevated.
fn system32(exe: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into())).join("System32").join(exe)
}

fn quiet(exe: &str, args: &[&str]) -> std::io::Result<Output> {
    Command::new(system32(exe)).args(args).creation_flags(0x0800_0000).output() // CREATE_NO_WINDOW
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// Opens a file, settings page or program. False if it failed or UAC was declined.
pub fn open(file: impl AsRef<OsStr>, args: &str, elevate: bool) -> bool {
    let (verb, file, args) = (wide(if elevate { "runas" } else { "open" }), wide(file), wide(args));
    unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), args.as_ptr(), null(), 1) as isize > 32 }
}

pub fn open_system(exe: &str, args: &str, elevate: bool) -> bool {
    open(system32(exe), args, elevate)
}

pub fn restart_as_admin() -> bool {
    std::env::current_exe().is_ok_and(|e| open(e, "", true))
}

pub fn show_in_explorer(p: &Path) {
    let explorer = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into())).join("explorer.exe");
    let _ = Command::new(explorer).raw_arg(format!("/select,\"{}\"", p.display())).spawn();
}

/// The first of `names` that is running.
pub fn running(names: &[&'static str]) -> Option<&'static str> {
    if names.is_empty() { return None }
    let mut s = System::new().ok()?;
    s.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    names.iter().copied().find(|n| s.processes().values().any(|p| p.name().eq_ignore_ascii_case(n)))
}

pub fn reboot_pending() -> bool {
    [r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
     r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending"]
        .iter().any(|k| HKLM.open_subkey(k).is_ok())
}

/// Restarts what it stopped when dropped, even if cleaning panics.
pub struct StoppedServices(Vec<&'static str>);

impl StoppedServices {
    pub fn stop(names: &[&'static str]) -> Result<Self, String> {
        let stopped = |n: &str| quiet("sc.exe", &["query", n]).is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("STOPPED"));
        let mut done = Self(vec![]);
        for n in names {
            if stopped(n) { continue }
            let _ = quiet("net.exe", &["stop", n, "/y"]);
            if !stopped(n) { return Err("Skipped: Windows Update is busy, try again later".into()) }
            done.0.push(n);
        }
        Ok(done)
    }
}

impl Drop for StoppedServices {
    fn drop(&mut self) {
        for n in &self.0 { let _ = quiet("net.exe", &["start", n]); }
    }
}

pub fn clear_delivery_optimization() -> Result<(), String> {
    let out = quiet(r"WindowsPowerShell\v1.0\powershell.exe",
        &["-NoProfile", "-NonInteractive", "-Command", "$ErrorActionPreference='Stop'; Delete-DeliveryOptimizationCache -Force"]);
    if out.is_ok_and(|o| o.status.success()) { Ok(()) } else { Err("Windows could not clear this cache".into()) }
}

pub fn recycle_bin() -> Tally {
    let mut i = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
    let ok = unsafe { SHQueryRecycleBinW(null(), &mut i) } >= 0;
    if ok { Tally { bytes: i.i64Size as u64, files: i.i64NumItems as u64, skipped: 0 } } else { Tally::default() }
}

pub fn empty_recycle_bin() -> Result<(), String> {
    if recycle_bin().files == 0 { return Ok(()) }
    // 7 = no confirmation (we already asked), no progress window, no sound
    let hr = unsafe { SHEmptyRecycleBinW(null_mut(), null(), 7) };
    if hr >= 0 { Ok(()) } else { Err("Windows could not empty the Recycle Bin".into()) }
}

// ---- Startup apps ----

pub struct Startup {
    pub name: String,
    pub command: String,
    pub enabled: bool,
    pub all_users: bool,
    /// Windows Security: Sweep will not switch it off.
    pub locked: bool,
    approved: &'static str,
}

const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

fn hive(all_users: bool) -> &'static RegKey {
    if all_users { HKLM } else { HKCU }
}

/// Task Manager stores 02 (or 06) for on and 03 (or 07) for off; no value means on.
fn flag_enabled(bytes: &[u8]) -> bool {
    bytes.first().is_none_or(|b| b & 1 == 0)
}

pub fn startup_apps() -> Vec<Startup> {
    let mut v = Vec::new();
    let mut push = |name: String, command: String, all_users: bool, approved: &'static str| {
        let enabled = hive(all_users).open_subkey(format!(r"{APPROVED}\{approved}"))
            .and_then(|k| k.get_raw_value(&name)).map_or(true, |r| flag_enabled(&r.bytes));
        let locked = name.eq_ignore_ascii_case("SecurityHealth");
        v.push(Startup { name, command, enabled, all_users, locked, approved });
    };
    for (all, path, approved) in [(false, RUN, "Run"), (true, RUN, "Run"), (true, RUN32, "Run32")] {
        let Ok(k) = hive(all).open_subkey(path) else { continue };
        for (name, val) in k.enum_values().flatten() {
            if !name.is_empty() { push(name, val.to_string(), all, approved) }
        }
    }
    for (all, var) in [(false, "APPDATA"), (true, "ProgramData")] {
        let Some(base) = std::env::var_os(var) else { continue };
        let dir = Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.eq_ignore_ascii_case("desktop.ini") { push(name, e.path().display().to_string(), all, "StartupFolder") }
        }
    }
    v.sort_by_key(|s| (!s.enabled, s.name.to_lowercase()));
    v
}

/// Same switch Task Manager uses. The app's own startup entry is never removed.
pub fn set_startup(s: &Startup, on: bool) -> std::io::Result<()> {
    let mut bytes = vec![0u8; 12];
    bytes[0] = if on { 2 } else { 3 };
    if !on {
        // Time it was disabled, in 100 ns ticks since 1601
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64 / 100 + 116_444_736_000_000_000;
        bytes[4..].copy_from_slice(&t.to_le_bytes());
    }
    hive(s.all_users).create_subkey_with_flags(format!(r"{APPROVED}\{}", s.approved), KEY_SET_VALUE)?.0
        .set_raw_value(&s.name, &RegValue { bytes: bytes.into(), vtype: REG_BINARY })
}

// ---- Live stats ----

pub struct Disk {
    pub mount: PathBuf,
    pub kind: String,
    pub total: u64,
    pub free: u64,
}

pub fn disks() -> Vec<Disk> {
    let Ok(d) = Disks::new_with_refreshed_list() else { return vec![] };
    d.iter().filter(|d| !d.is_removable() && d.total_space() > 0).map(|d| Disk {
        mount: d.mount_point().into(), kind: d.kind().to_string(), total: d.total_space(), free: d.available_space(),
    }).collect()
}

pub struct Sample {
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub uptime: u64,
    pub disks: Vec<Disk>,
    /// (name, processes, bytes), largest first
    pub apps: Vec<(String, usize, u64)>,
}

/// Samples every 2 seconds, and only while someone is looking.
pub fn sampler(visible: &AtomicBool, mut send: impl FnMut(Sample) -> bool) {
    let Ok(mut s) = System::new() else { return };
    s.refresh_cpu_usage();
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    loop {
        if visible.load(Relaxed) {
            s.refresh_cpu_usage();
            s.refresh_memory();
            s.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_memory());
            let mut by: HashMap<String, (usize, u64)> = HashMap::new();
            for p in s.processes().values() {
                let e = by.entry(p.name().to_string_lossy().into_owned()).or_default();
                e.0 += 1;
                e.1 += p.memory();
            }
            let mut apps: Vec<_> = by.into_iter().map(|(n, (c, b))| (n, c, b)).collect();
            apps.sort_by_key(|a| std::cmp::Reverse(a.2));
            apps.truncate(25);
            let sample = Sample {
                cpu: s.global_cpu_usage(), mem_used: s.used_memory(), mem_total: s.total_memory(),
                uptime: System::uptime().unwrap_or(0), disks: disks(), apps,
            };
            if !send(sample) { return }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

// ---- History of what was freed ----

fn history_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Sweep\history.csv"))
}

/// (unix seconds, bytes) per cleanup, oldest first
pub fn history() -> Vec<(u64, u64)> {
    let text = history_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    text.lines().filter_map(|l| { let (a, b) = l.split_once(',')?; Some((a.parse().ok()?, b.parse().ok()?)) }).collect()
}

pub fn record(bytes: u64) {
    use std::io::Write;
    let Some(f) = history_file() else { return };
    let _ = f.parent().map(std::fs::create_dir_all);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(f) {
        let _ = writeln!(f, "{now},{bytes}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_flags() {
        for (b, on) in [(2, true), (6, true), (3, false), (7, false)] { assert_eq!(flag_enabled(&[b, 0, 0]), on) }
        assert!(flag_enabled(&[]));
    }

    #[test]
    fn startup_switch_round_trips() {
        // A name no app uses, so nothing real is switched. Removed again below.
        let s = Startup { name: "SweepSelfTest".into(), command: String::new(), enabled: true, all_users: false, locked: false, approved: "Run" };
        let key = HKCU.create_subkey_with_flags(format!(r"{APPROVED}\Run"), KEY_ALL_ACCESS).unwrap().0; // absent on a fresh account
        for on in [false, true] {
            set_startup(&s, on).unwrap();
            let v = key.get_raw_value(&s.name).unwrap();
            assert_eq!((v.bytes.len(), flag_enabled(&v.bytes)), (12, on));
        }
        key.delete_value(&s.name).unwrap();
    }

    #[test]
    fn reads_live_system() {
        assert!(!disks().is_empty());
        let mut got = None;
        sampler(&AtomicBool::new(true), |s| { got = Some(s); false });
        let s = got.unwrap();
        assert!(s.mem_used > 0 && s.mem_used < s.mem_total && !s.apps.is_empty() && s.uptime > 0);
    }
}
