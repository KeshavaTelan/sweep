# Sweep: single source of truth

Read this before changing anything. If another document disagrees with this file, this file wins.
If the **code** disagrees with this file, one of them is a bug: find out which, and fix it.
Any change to behaviour, safety rules, build or release steps must update this file in the same commit.

Last updated: 2026-12-23. Version: 0.1.0.

## 1. What Sweep is

A Windows cleaner in Rust: one portable exe, no installer, no network access of its own.
Goals: free disk space safely, help Windows run smoothly, show statistics, have a clean UI, and stay light.

Priorities, in order: never delete something the user needs, tell the truth about what happened, simplicity, speed.

## 2. Pages

| Page | What it does |
|---|---|
| Overview | Selected and review totals, live processor and memory graphs (2 minutes), drives, tips, history of space freed |
| Cleanup | Scans the fixed list in section 4 and deletes what is ticked, after a confirmation |
| Projects and big files | Finds rebuildable project folders and the 50 largest files over 250 MB. Big files are shown, never deleted |
| Startup apps | Turns startup entries on or off with the same registry switch as Task Manager |
| Memory use | Top 25 apps by memory, grouped by name. Read-only |
| Tools | Opens Windows' own tools (section 6) |
| Off limits | Explains what Sweep will not touch |

Tips on Overview: restart pending, drive under 10% free, hibernation file when C: is low, memory at 85% or more,
more than 6 startup apps, 7 or more days without a restart.

Command line: `sweep.exe [start of a page name] [light|dark]`, for example `sweep.exe cleanup light`.

## 3. Safety rules (do not weaken)

1. **Only `src/clean.rs` deletes user files**, and only from the fixed list or a verified project folder.
2. **`is_protected` is the last check before deleting.** It refuses drive roots, shallow paths, `..`, Program Files, the user profile and
   AppData roots, everything in Windows except a short allow-list, and everything in ProgramData except `Microsoft\Windows\WER`.
3. **Links are never followed.** A symlink or junction is skipped. In project folders the link itself is removed, never its target.
4. **Folders are held open while being emptied** (`pin`), so another program cannot swap one for a link while Sweep runs as administrator.
5. **Temp files newer than 24 hours are kept.** Both created and modified dates count.
6. **Caches of running apps are skipped.** Files in use are skipped and counted.
7. **`Safe` means it comes back by itself, and is ticked by default. `Review` is never ticked by default.** When unsure, use `Review`.
8. **Always confirm before deleting.** Deleted files do not go to the Recycle Bin, and the dialog says so.
9. **Project folders are checked again just before deletion.**
   - `node_modules`: needs `package.json` beside it and a lockfile there or up to 4 folders above. This rules out most installed apps.
   - `.next`: needs `package.json` beside it.
   - `target`: needs `Cargo.toml` beside it and `CACHEDIR.TAG` inside.
   - Never inside AppData or a folder whose name starts with a dot.
10. **Windows Update downloads:** refused while a restart is pending. Services are stopped first and restarted by a destructor,
    so do not set `panic = "abort"`.
11. **System programs run by full path** from System32, never by searching PATH. Exception: the pnpm tool, which is not elevated.
12. **Unknown is not zero.** A folder we may not read shows "Unknown".

### Never delete, and never add

| Item | Why |
|---|---|
| `Windows\WinSxS` by hand | Can break booting and updates. Use DISM, which is in Tools |
| `Windows\Installer` | Needed to update, repair and uninstall programs |
| System32, SysWOW64, drivers | Windows itself |
| `Windows\Prefetch` | Makes app launches faster |
| Registry "cleaning" | No speed gain, and Microsoft does not support it |
| pagefile.sys, swapfile.sys | Virtual memory |
| Cookies, passwords, history | Browser caches only |
| Documents, Desktop, Pictures, Downloads | The user's files |
| The pnpm store folder | Projects can link into it. Use `pnpm store prune` |
| RAM "boosters" | They slow Windows down |

## 4. Cleanup list (`catalog()` in `src/clean.rs`)

Entries whose folder does not exist are hidden.

| Group | Safe | Review |
|---|---|---|
| Windows | Temporary files, error reports, graphics shader cache. *Administrator:* Windows temporary files, update downloads, Delivery Optimization, system error reports | App crash dumps, Recycle Bin. *Administrator:* blue screen dumps |
| Browsers and apps | Chrome, Edge, Brave, Firefox, Discord, Slack, VS Code | |
| Developer | npm, pnpm metadata, Yarn, pip, Cargo registry, Go build, NuGet HTTP | npx packages, NuGet packages, Gradle, Playwright browsers |

To add one: confirm with the vendor's documentation that it is rebuilt automatically, add it to `catalog()` with honest wording,
list the app's process in `blockers` if it may be open, run the tests, and update this table.

## 5. Startup apps

Reads the `Run` keys (user, all users, 32-bit) and both Startup folders. State is stored in `Explorer\StartupApproved`:
an even first byte means on, odd means off. Microsoft does not document this format. The app's own entry is never removed.
All-user entries need administrator. Windows Security (`SecurityHealth`) is locked on. Store apps are not listed; the page links to Settings.

## 6. Tools

Administrator: DISM component cleanup (without `/ResetBase`, so updates can still be uninstalled), Disk Cleanup, hibernation on/off, DISM and SFC repair.
Not elevated: `pnpm store prune`, Optimize Drives, Storage Sense, power mode, visual effects, uninstall apps.

## 7. Code map

| File | Role |
|---|---|
| `src/main.rs` | Window, look, pages, background jobs |
| `src/clean.rs` | Cleanup list, protection, scanning, deleting |
| `src/finder.rs` | Parallel drive search |
| `src/system.rs` | Elevation, services, startup apps, live stats, history |
| `build.rs` | Writes product name and version into the exe (MSVC builds only) |
| `.github/workflows/build.yml` | Tests, builds, publishes releases |

Crates: `eframe` (egui with OpenGL), `sysinfo`, `windows-sys`, `winreg`, and `winresource` for building.

- Slow work runs on background threads, which send `Msg` values to the UI. Never block the UI thread.
- The window redraws only when something changes. Live stats run every 2 seconds, only on Overview and Memory use, and not when minimized.
- Fonts and icons come from Windows and are not shipped. Colours live in the `DARK` and `LIGHT` palettes; the app follows the Windows theme.
- The only file Sweep writes is `%LOCALAPPDATA%\Sweep\history.csv` (time, bytes).
- UI text is plain and short, and says what will happen.

Known limits: "last changed" for projects looks at top-level files and the git index only. Memory totals count shared memory more than once.
Sizes can overstate the space freed when files are hard-linked, as pnpm does. The exe has no icon in Explorer.

## 8. Build and test

Anywhere: install Rust and the Visual Studio C++ Build Tools, then run `cargo test` and `cargo build --release`.

On the original development PC there is no Visual Studio, so `build.ps1` (not in git) uses a self-contained toolchain:
`.\build.ps1` for a release build, `.\build.ps1 test` for the tests. It lives in `E:\rust-toolchain`, uses `stable-x86_64-pc-windows-gnullvm`
with Rust's bundled linker, and is configured in `E:\rust-toolchain\cargo\config.toml`. Do not commit those settings.

**Never test deletion on real user files.** Unit tests use temporary folders. To click through the app, point `LOCALAPPDATA`, `APPDATA`,
`USERPROFILE` and `CARGO_HOME` at a fake profile first, and do not run it as administrator: Windows folders and the Recycle Bin are still the real ones.

Tested on 2026-12-23: all 10 unit tests; a clean through the UI on a fake profile; drive search; light and dark themes.
**Not tested:** anything that needs administrator, the Tools buttons, deleting project folders through the UI, and publishing a release from a tag.
The GitHub workflow's test and build steps passed on 2026-12-23.

Measured: 5.7 MB exe, about 60 MB private memory, close to 0% processor when idle.

## 9. Release and signing

1. Set `version` in `Cargo.toml`, build once so `Cargo.lock` updates, and commit.
2. Push a matching tag, such as `v0.1.0`. GitHub Actions tests, builds, checks the version details and publishes the exe with a SHA-256 file.

Decisions: MIT license, public repository, free signing through SignPath Foundation. Certum (paid) is the fallback.
Azure Artifact Signing was ruled out because individual sign-up is limited to a few countries.

SignPath needs: only open-source parts, a published release, two-factor login, the README's privacy, uninstall and "Code signing policy" sections,
and "Sweep" as the product name in the exe. Add their required attribution to the README only after approval. Never claim releases are signed before they are.

## 10. Status

- [x] App built, and tested as listed in section 8
- [x] License, README and GitHub workflow written
- [x] First commit made locally
- [x] Create the public GitHub repository `KeshavaTelan/sweep`
- [x] Push, and check that the workflow passes
- [ ] Publish `v0.1.0`
- [ ] Apply at https://signpath.org/apply
- [ ] Add signing to the workflow once approved

## 11. Working rules for agents

- Ask before publishing, pushing, or deleting anything the user did not mention.
- Never put the user's personal email in commits or files. Commits use the GitHub `noreply` address in this repository's git settings.
- Keep it simple: fewest files and dependencies that work. Any change to deletion logic needs a test.
- Keep commands quick: run independent checks in parallel, but never skip one.
- Report honestly what was and was not tested.
