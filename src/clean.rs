//! What may be deleted, and the only code in the app that deletes anything.
use crate::system;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, SystemTime},
};

const DAY: Duration = Duration::from_secs(86_400);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Risk {
    /// Rebuilt or re-downloaded automatically. Ticked by default.
    Safe,
    /// Harmless to Windows, but you may miss it. Never ticked by default.
    Review,
}

pub enum Action {
    Files(Vec<PathBuf>),
    UpdateDownloads(PathBuf),
    DeliveryOptimization(PathBuf),
    RecycleBin,
}

pub struct Category {
    pub group: &'static str,
    pub name: &'static str,
    pub what: &'static str,
    pub risk: Risk,
    pub admin: bool,
    /// Skipped while any of these are running.
    pub blockers: &'static [&'static str],
    pub min_age: Option<Duration>,
    pub action: Action,
}

/// Shown on the "Off limits" page. `is_protected` enforces the paths.
pub const OFF_LIMITS: &[(&str, &str)] = &[
    (r"C:\Windows\WinSxS", "The component store. Hand-deleting files here can stop Windows from booting or updating. Use Tools > Clean up old Windows updates, which asks Windows to do it."),
    (r"C:\Windows\Installer", "Looks like junk, but programs need these files to update, repair or uninstall. Microsoft says not to delete them."),
    (r"C:\Windows\System32 and SysWOW64", "Windows itself, including DriverStore, where your drivers live."),
    (r"C:\Windows\Prefetch", "Tiny, and Windows uses it to start apps faster. Clearing it makes the next launches slower."),
    ("The registry", "Registry cleaners do not make Windows faster, and Microsoft does not support them. Sweep never cleans it."),
    ("pagefile.sys and swapfile.sys", "Virtual memory. Windows sizes it by itself, and removing it causes crashes when memory runs out."),
    (r"C:\Program Files and ProgramData", "Installed programs and their data. Uninstall programs from Settings instead."),
    ("Passwords, cookies and history", "Sweep clears browser caches only. You stay signed in."),
    ("Documents, Desktop, Pictures, Downloads", "Your files. Sweep can show you big ones, but never deletes them."),
    ("Memory \"boosters\"", "Emptying RAM forces Windows to reload everything from disk, which is slower. Close or disable heavy apps instead."),
];

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn subdirs(p: &Path) -> Vec<PathBuf> {
    fs::read_dir(p).into_iter().flatten().flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path()).collect()
}

pub fn catalog() -> Vec<Category> {
    let (Some(local), Some(roaming), Some(home), Some(win), Some(pdata)) =
        (env("LOCALAPPDATA"), env("APPDATA"), env("USERPROFILE"), env("SystemRoot"), env("ProgramData"))
    else { return vec![] };

    let chromium = |base: PathBuf| -> Vec<PathBuf> {
        subdirs(&base).iter()
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == "Default" || n.starts_with("Profile ")))
            .flat_map(|p| ["Cache", "Code Cache", "GPUCache"].map(|c| p.join(c)))
            .collect()
    };
    let electron = |base: PathBuf| ["Cache", "Code Cache", "GPUCache", "CachedData"].map(|c| base.join(c)).to_vec();
    let cargo = env("CARGO_HOME").unwrap_or_else(|| home.join(".cargo"));

    let mut v = Vec::new();
    let mut add = |group, name, what, risk, admin, blockers, min_age, action| {
        v.push(Category { group, name, what, risk, admin, blockers, min_age, action })
    };
    use Action::*;
    use Risk::*;

    const W: &str = "Windows";
    add(W, "Temporary files", "Leftovers from apps and installers. Anything newer than 24 hours is kept.",
        Safe, false, &[], Some(DAY), Files(vec![local.join("Temp")]));
    add(W, "Windows temporary files", "Leftovers from system services. Anything newer than 24 hours is kept.",
        Safe, true, &[], Some(DAY), Files(vec![win.join("Temp")]));
    add(W, "Downloaded update installers", "Setup files for Windows updates. Installed updates stay installed; pending ones download again.",
        Safe, true, &[], None, UpdateDownloads(win.join(r"SoftwareDistribution\Download")));
    add(W, "Delivery Optimization cache", "Update pieces kept to share with other PCs.",
        Safe, true, &[], None, DeliveryOptimization(win.join(r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache")));
    add(W, "Error reports", "Crash reports queued for or already sent to Microsoft.",
        Safe, false, &[], None, Files(vec![local.join(r"Microsoft\Windows\WER\ReportArchive"), local.join(r"Microsoft\Windows\WER\ReportQueue")]));
    add(W, "System error reports", "Crash reports from Windows and system services.",
        Safe, true, &[], None, Files(vec![pdata.join(r"Microsoft\Windows\WER\ReportArchive"), pdata.join(r"Microsoft\Windows\WER\ReportQueue")]));
    add(W, "Graphics shader cache", "Rebuilt by your games and apps. The first launch afterwards can stutter.",
        Safe, false, &[], None, Files(vec![local.join("D3DSCache"), local.join(r"NVIDIA\DXCache"), local.join(r"NVIDIA\GLCache"), local.join(r"AMD\DxCache")]));
    add(W, "App crash dumps", "Only useful if you are debugging an app that crashed.",
        Review, false, &[], None, Files(vec![local.join("CrashDumps")]));
    add(W, "Blue screen dumps", "Keep these if you are still investigating a blue screen.",
        Review, true, &[], None, Files(vec![win.join("Minidump"), win.join("MEMORY.DMP"), win.join("LiveKernelReports")]));
    add(W, "Recycle Bin", "Files you deleted, on every drive. They cannot be restored afterwards.",
        Review, false, &[], None, RecycleBin);

    const B: &str = "Browsers and apps";
    const KEEP: &str = "Cached pages and images. Passwords, cookies and history are kept.";
    add(B, "Google Chrome", KEEP, Safe, false, &["chrome.exe"], None, Files(chromium(local.join(r"Google\Chrome\User Data"))));
    add(B, "Microsoft Edge", KEEP, Safe, false, &["msedge.exe"], None, Files(chromium(local.join(r"Microsoft\Edge\User Data"))));
    add(B, "Brave", KEEP, Safe, false, &["brave.exe"], None, Files(chromium(local.join(r"BraveSoftware\Brave-Browser\User Data"))));
    add(B, "Firefox", KEEP, Safe, false, &["firefox.exe"], None,
        Files(subdirs(&local.join(r"Mozilla\Firefox\Profiles")).iter().map(|p| p.join("cache2")).collect()));
    add(B, "Discord", "Cached images and media.", Safe, false, &["Discord.exe"], None, Files(electron(roaming.join("discord"))));
    add(B, "Slack", "Cached images and media.", Safe, false, &["slack.exe"], None, Files(electron(roaming.join("Slack"))));
    add(B, "Visual Studio Code", "Cached code and web data. Settings and extensions are kept.",
        Safe, false, &["Code.exe"], None, Files(electron(roaming.join("Code"))));

    const D: &str = "Developer caches";
    let npm = local.join("npm-cache");
    add(D, "npm download cache", "Packages download again on the next install. Your projects are not touched.",
        Safe, false, &[], None, Files(vec![npm.join("_cacache"), npm.join("_logs")]));
    add(D, "npx packages", "Tools run through npx. Close anything started with npx first, such as MCP servers.",
        Review, false, &[], None, Files(vec![npm.join("_npx")]));
    add(D, "pnpm metadata cache", "Package listings only. For the pnpm store, use Tools > Prune pnpm store.",
        Safe, false, &[], None, Files(vec![local.join("pnpm-cache")]));
    add(D, "Yarn cache", "Packages download again when needed.", Safe, false, &[], None, Files(vec![local.join(r"Yarn\Cache")]));
    add(D, "pip cache", "Packages download again when needed.", Safe, false, &[], None, Files(vec![local.join(r"pip\Cache")]));
    add(D, "Cargo registry cache", "Crates download again on the next build.",
        Safe, false, &["cargo.exe", "rust-analyzer.exe"], None, Files(vec![cargo.join(r"registry\cache"), cargo.join(r"registry\src")]));
    add(D, "Go build cache", "Rebuilt on the next build.", Safe, false, &["go.exe"], None, Files(vec![local.join("go-build")]));
    add(D, "NuGet HTTP cache", "Package listings and downloads.", Safe, false, &[], None, Files(vec![local.join(r"NuGet\v3-cache")]));
    add(D, "NuGet packages", "Every .NET project restores its packages again, which can be a large download.",
        Review, false, &["devenv.exe", "dotnet.exe"], None, Files(vec![home.join(r".nuget\packages")]));
    add(D, "Gradle caches", "The next Android or Java build is slow and downloads everything again.",
        Review, false, &["java.exe", "studio64.exe"], None, Files(vec![home.join(r".gradle\caches")]));
    add(D, "Playwright browsers", "Tests fail until you run \"npx playwright install\".",
        Review, false, &[], None, Files(vec![local.join("ms-playwright")]));

    for c in &mut v {
        if let Files(roots) = &mut c.action {
            roots.retain(|r| fs::symlink_metadata(r).is_ok_and(|m| !is_link(&m)) && !is_protected(r));
        }
    }
    v.retain(|c| !matches!(&c.action, Files(r) if r.is_empty()));
    v
}

/// Last line of defence: true for any path that must not be emptied, whatever
/// the catalog or an environment variable says.
pub fn is_protected(p: &Path) -> bool {
    let comps: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    // Must be absolute, free of "..", and at least two levels below a drive root.
    if !p.is_absolute() || comps.len() < 4 || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return true;
    }
    let s = p.to_string_lossy().to_lowercase().replace('/', "\\");
    let within = |a: &str, b: &str| a == b || a.starts_with(&format!("{b}\\"));
    let var = |n| env(n).map(|p| p.to_string_lossy().to_lowercase());

    if let Some(win) = var("SystemRoot") {
        // Inside Windows, only these are ever allowed.
        const OK: &[&str] = &["temp", r"softwaredistribution\download", "minidump", "memory.dmp", "livekernelreports",
            r"serviceprofiles\networkservice\appdata\local\microsoft\windows\deliveryoptimization\cache"];
        if within(&s, &win) && !OK.iter().any(|o| within(&s, &format!("{win}\\{o}"))) {
            return true;
        }
    }
    for n in ["ProgramFiles", "ProgramFiles(x86)"] {
        if var(n).is_some_and(|d| within(&s, &d)) { return true; }
    }
    if let Some(pd) = var("ProgramData") {
        if within(&s, &pd) && !within(&s, &format!(r"{pd}\microsoft\windows\wer")) { return true; }
    }
    // The profile, and anything that contains it or the AppData roots.
    ["USERPROFILE", "LOCALAPPDATA", "APPDATA"].iter().filter_map(|n| var(n)).any(|d| within(&d, &s))
}

pub fn is_link(m: &Metadata) -> bool {
    m.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT: symlinks, junctions, cloud placeholders
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Tally {
    pub bytes: u64,
    pub files: u64,
    pub skipped: u64,
}

impl std::ops::AddAssign for Tally {
    fn add_assign(&mut self, o: Self) {
        self.bytes += o.bytes;
        self.files += o.files;
        self.skipped += o.skipped;
    }
}

/// Holds a directory open without sharing delete access, so it cannot be renamed
/// or replaced by a junction while we work inside it. That matters when elevated:
/// otherwise another program could redirect our deletes to a system folder.
fn pin(dir: &Path) -> Option<File> {
    let f = OpenOptions::new().read(true)
        .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE
        .custom_flags(0x0200_0000 | 0x0020_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
        .open(dir).ok()?;
    let m = f.metadata().ok()?;
    (m.is_dir() && !is_link(&m)).then_some(f)
}

fn too_new(m: &Metadata, cutoff: Option<SystemTime>) -> bool {
    // Extracted files keep old modified dates, so the creation date counts too.
    cutoff.is_some_and(|c| [m.modified(), m.created()].into_iter().any(|t| t.map_or(true, |t| t > c)))
}

/// Counts (or deletes) everything below `dir`. Links are never followed or removed.
fn walk(dir: &Path, cutoff: Option<SystemTime>, delete: bool, stop: &AtomicBool, t: &mut Tally) {
    let _pin = if delete {
        let Some(p) = pin(dir) else { t.skipped += 1; return };
        Some(p)
    } else { None };
    let Ok(entries) = fs::read_dir(dir) else { t.skipped += 1; return };
    for e in entries.flatten() {
        if stop.load(Relaxed) { return }
        // On Windows this comes from the directory listing: no extra disk access.
        let Ok(m) = e.metadata() else { t.skipped += 1; continue };
        if is_link(&m) { continue }
        if m.is_dir() {
            walk(&e.path(), cutoff, delete, stop, t);
            if delete && !too_new(&m, cutoff) {
                let _ = fs::remove_dir(e.path()); // only succeeds when empty
            }
        } else if !too_new(&m, cutoff) {
            if delete && fs::remove_file(e.path()).is_err() {
                t.skipped += 1; // in use, or no permission
            } else {
                t.bytes += m.len();
                t.files += 1;
            }
        }
    }
}

fn run(root: &Path, min_age: Option<Duration>, delete: bool, stop: &AtomicBool) -> Tally {
    let mut t = Tally::default();
    let cutoff = min_age.and_then(|a| SystemTime::now().checked_sub(a));
    match fs::symlink_metadata(root) {
        Ok(m) if is_link(&m) || (delete && is_protected(root)) => t.skipped += 1,
        Ok(m) if m.is_dir() => walk(root, cutoff, delete, stop, &mut t),
        Ok(m) if !delete || fs::remove_file(root).is_ok() => { t.bytes = m.len(); t.files = 1 }
        Ok(_) => t.skipped = 1,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => t.skipped = 1, // exists, but we may not look
    }
    t
}

pub fn measure(root: &Path, min_age: Option<Duration>, stop: &AtomicBool) -> Tally {
    run(root, min_age, false, stop)
}

/// Empties a build folder found by the finder, then removes the folder itself.
pub fn delete_artifact(dir: &Path, stop: &AtomicBool) -> Tally {
    // Checked again here: the project may have changed since the scan.
    if crate::finder::artifact(dir).is_none() {
        return Tally { skipped: 1, ..Default::default() };
    }
    let t = run(dir, None, true, stop);
    remove_links(dir);
    let _ = fs::remove_dir(dir);
    t
}

/// pnpm and npm workspaces fill node_modules with junctions. Removing a junction
/// with remove_dir deletes the link only, never what it points to.
fn remove_links(dir: &Path) {
    let Some(_pin) = pin(dir) else { return };
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if is_link(&m) {
            let _ = fs::remove_dir(e.path()).or_else(|_| fs::remove_file(e.path()));
        } else if m.is_dir() {
            remove_links(&e.path());
            let _ = fs::remove_dir(e.path());
        }
    }
}

impl Category {
    pub fn scan(&self, stop: &AtomicBool) -> Tally {
        match &self.action {
            Action::Files(roots) => {
                let mut t = Tally::default();
                for r in roots { t += measure(r, self.min_age, stop) }
                t
            }
            Action::UpdateDownloads(p) | Action::DeliveryOptimization(p) => measure(p, None, stop),
            Action::RecycleBin => system::recycle_bin(),
        }
    }

    /// Err explains why nothing was attempted.
    pub fn clean(&self, stop: &AtomicBool) -> Result<Tally, String> {
        if self.admin && !system::is_admin() {
            return Err("Needs administrator".into());
        }
        if let Some(b) = system::running(self.blockers) {
            return Err(format!("Skipped: close {b} first"));
        }
        match &self.action {
            Action::Files(roots) => {
                let mut t = Tally::default();
                for r in roots { t += run(r, self.min_age, true, stop) }
                Ok(t)
            }
            Action::UpdateDownloads(p) => {
                if system::reboot_pending() {
                    return Err("Skipped: restart to finish installing updates first".into());
                }
                let _services = system::StoppedServices::stop(&["wuauserv", "bits"])?; // restarted on drop
                Ok(run(p, None, true, stop))
            }
            Action::DeliveryOptimization(p) => {
                let before = measure(p, None, stop);
                system::clear_delivery_optimization()?;
                let after = measure(p, None, stop);
                Ok(Tally { bytes: before.bytes.saturating_sub(after.bytes), files: before.files.saturating_sub(after.files), skipped: 0 })
            }
            Action::RecycleBin => {
                let before = system::recycle_bin();
                system::empty_recycle_bin()?;
                Ok(before)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn sandbox(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sweep-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn junction(link: &Path, target: &Path) {
        let win = |p: &Path| p.to_string_lossy().replace('/', "\\"); // mklink rejects forward slashes
        assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(win(link)).arg(win(target)).output().unwrap().status.success());
    }
    const GO: AtomicBool = AtomicBool::new(false);

    #[test]
    fn protected_paths() {
        let win = env("SystemRoot").unwrap();
        let home = env("USERPROFILE").unwrap();
        for p in [PathBuf::from(r"C:\"), r"C:\foo".into(), r"relative\a\b\c".into(), win.clone(), win.join("WinSxS"), win.join(r"Installer\x"),
            win.join(r"System32\drivers"), win.join("Prefetch"), win.join(r"Temp\..\System32"), win.join("Temporary"), home.clone(),
            home.parent().unwrap().into(), home.join("AppData"), env("LOCALAPPDATA").unwrap(), env("APPDATA").unwrap(),
            env("ProgramFiles").unwrap().join(r"App\node_modules"), env("ProgramData").unwrap().join("Package Cache")] {
            assert!(is_protected(&p), "{p:?} must be protected");
        }
        for p in [win.join("Temp"), win.join(r"SoftwareDistribution\Download"), env("LOCALAPPDATA").unwrap().join("Temp")] {
            assert!(!is_protected(&p), "{p:?} must be allowed");
        }
    }

    #[test]
    fn catalog_never_lists_protected_paths() {
        let cats = catalog();
        assert!(cats.len() > 5);
        for c in &cats {
            match &c.action {
                Action::Files(r) => r.iter().for_each(|r| assert!(!is_protected(r), "{r:?}")),
                Action::UpdateDownloads(p) | Action::DeliveryOptimization(p) => assert!(!is_protected(p)),
                Action::RecycleBin => {}
            }
        }
    }

    #[test]
    fn deletes_contents_but_never_follows_junctions() {
        let base = sandbox("junction");
        let (root, outside) = (base.join("cache"), base.join("precious"));
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("a/b/junk.bin"), [0; 1000]).unwrap();
        fs::write(outside.join("keep.txt"), "keep").unwrap();
        junction(&root.join("link"), &outside);

        assert_eq!(measure(&root, None, &GO), Tally { bytes: 1000, files: 1, skipped: 0 });
        let t = run(&root, None, true, &GO);
        assert_eq!((t.bytes, t.files), (1000, 1));
        assert!(root.exists() && !root.join("a").exists());
        assert!(outside.join("keep.txt").exists());
        // A root that is itself a junction is refused.
        assert_eq!(run(&root.join("link"), None, true, &GO).files, 0);
        assert!(outside.join("keep.txt").exists());
        fs::remove_dir(root.join("link")).unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn recent_and_locked_files_survive() {
        let base = sandbox("age");
        fs::write(base.join("new.tmp"), "x").unwrap();
        assert_eq!(run(&base, Some(DAY), true, &GO).files, 0);
        assert!(base.join("new.tmp").exists());

        let lock = OpenOptions::new().read(true).share_mode(0).open(base.join("new.tmp")).unwrap();
        assert_eq!(run(&base, None, true, &GO), Tally { bytes: 0, files: 0, skipped: 1 });
        drop(lock);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn artifact_needs_a_real_project_and_keeps_link_targets() {
        let base = sandbox("artifact");
        let (nm, store) = (base.join("app/node_modules"), base.join("store"));
        fs::create_dir_all(nm.join("pkg")).unwrap();
        fs::create_dir_all(&store).unwrap();
        fs::write(nm.join("pkg/index.js"), "1234").unwrap();
        fs::write(store.join("shared.js"), "shared").unwrap();
        junction(&nm.join("linked"), &store);

        assert_eq!(delete_artifact(&nm, &GO).files, 0, "no package.json: refused");
        fs::write(base.join("app/package.json"), "{}").unwrap();
        assert_eq!(delete_artifact(&nm, &GO).files, 0, "no lockfile: refused");
        fs::write(base.join("app/package-lock.json"), "{}").unwrap();
        assert_eq!(delete_artifact(&nm, &GO).files, 1);
        assert!(!nm.exists() && store.join("shared.js").exists());
        fs::remove_dir_all(base).unwrap();
    }
}
