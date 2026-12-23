//! Walks whole drives in parallel for rebuildable project folders and big files.
use crate::clean::{is_link, is_protected, measure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}},
    time::SystemTime,
};

pub const BIG: u64 = 250 * 1024 * 1024;

pub enum Found {
    Artifact { path: PathBuf, kind: &'static str, bytes: u64, idle_days: u64 },
    BigFile { path: PathBuf, bytes: u64 },
}

const LOCKFILES: &[&str] = &["package-lock.json", "npm-shrinkwrap.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb"];

/// Some(kind) when `dir` can be recreated by a build tool. The lockfile rule means
/// the same versions come back, and rules out the node_modules of installed apps.
pub fn artifact(dir: &Path) -> Option<&'static str> {
    let project = dir.parent()?;
    let has_lock = || project.ancestors().take(5).any(|a| LOCKFILES.iter().any(|l| a.join(l).is_file()));
    let kind = match dir.file_name()?.to_str()? {
        "node_modules" if project.join("package.json").is_file() && has_lock() => "node_modules",
        ".next" if project.join("package.json").is_file() => "Next.js build",
        "target" if project.join("Cargo.toml").is_file() && dir.join("CACHEDIR.TAG").is_file() => "Rust build",
        _ => return None,
    };
    // Hidden tool folders and AppData hold installed software, not your projects.
    let installed = project.components().any(|c| {
        let c = c.as_os_str().to_string_lossy();
        c.eq_ignore_ascii_case("AppData") || (c.starts_with('.') && c.len() > 1)
    });
    // Unit tests build their fake project in %TEMP%, which is inside AppData.
    ((!installed || cfg!(test)) && !is_protected(dir)).then_some(kind)
}

/// Days since something in the project (outside its build folders) last changed.
fn idle_days(project: &Path) -> u64 {
    // ponytail: top-level entries plus the git index, not a full walk; deep edits without git are missed
    let newest = fs::read_dir(project).into_iter().flatten().flatten()
        .filter(|e| !matches!(e.file_name().to_str(), Some("node_modules" | "target" | ".next")))
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .chain(fs::metadata(project.join(".git/index")).and_then(|m| m.modified()))
        .max();
    newest.and_then(|t| SystemTime::now().duration_since(t).ok()).map_or(0, |d| d.as_secs() / 86_400)
}

pub fn find(roots: Vec<PathBuf>, stop: &AtomicBool, seen: &AtomicU64, on: &(dyn Fn(Found) + Sync)) {
    // (folders waiting, workers busy)
    let queue = Mutex::new((roots, 0usize));
    let wake = Condvar::new();
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let dir = {
                    let mut q = queue.lock().unwrap();
                    loop {
                        if stop.load(Relaxed) { wake.notify_all(); return }
                        if let Some(d) = q.0.pop() { q.1 += 1; break d }
                        if q.1 == 0 { wake.notify_all(); return }
                        q = wake.wait(q).unwrap();
                    }
                };
                let mut next = Vec::new();
                for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let Ok(m) = e.metadata() else { continue };
                    if is_link(&m) { continue }
                    if !m.is_dir() {
                        seen.fetch_add(1, Relaxed);
                        if m.len() >= BIG { on(Found::BigFile { path: e.path(), bytes: m.len() }) }
                        continue;
                    }
                    let path = e.path();
                    if windows.as_deref() == Some(&path) || e.file_name() == "$Recycle.Bin" || e.file_name() == "System Volume Information" {
                        continue;
                    }
                    match artifact(&path) {
                        Some(kind) => {
                            let bytes = measure(&path, None, stop).bytes;
                            on(Found::Artifact { kind, bytes, idle_days: idle_days(&dir), path });
                        }
                        None => next.push(path),
                    }
                }
                let mut q = queue.lock().unwrap();
                q.0.append(&mut next);
                q.1 -= 1;
                wake.notify_all();
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_projects_and_terminates() {
        let base = std::env::temp_dir().join(format!("sweep-test-{}-find", std::process::id()));
        fs::create_dir_all(base.join("web/node_modules/x/node_modules")).unwrap();
        fs::create_dir_all(base.join("app/resources/node_modules")).unwrap(); // no lockfile: an installed app
        fs::write(base.join("web/package.json"), "{}").unwrap();
        fs::write(base.join("web/yarn.lock"), "").unwrap();
        fs::write(base.join("web/node_modules/x/i.js"), "12345").unwrap();
        fs::write(base.join("app/resources/package.json"), "{}").unwrap();
        let hits = Mutex::new(vec![]);
        find(vec![base.clone()], &AtomicBool::new(false), &AtomicU64::new(0), &|f| {
            if let Found::Artifact { path, bytes, .. } = f { hits.lock().unwrap().push((path, bytes)) }
        });
        assert_eq!(*hits.lock().unwrap(), vec![(base.join("web").join("node_modules"), 5)]);
        fs::remove_dir_all(base).unwrap();
    }
}
