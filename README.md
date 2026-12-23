# Sweep

A careful Windows cleaner written in Rust with [egui](https://github.com/emilk/egui).

- **Cleanup**: temp files, update downloads, browser, app and developer caches (npm, pip, Cargo and more)
- **Projects and big files**: rebuildable `node_modules`, `.next` and Rust `target` folders, plus the 50 largest files
- **Startup apps, Memory use, Tools**: what else affects speed, using Windows' own switches and tools
- **Off limits**: what it refuses to touch, and why

## Safety rules (`src/clean.rs`)

- Only a fixed list of cache folders can be emptied. `is_protected` blocks everything else, whatever the list says.
- Symlinks and junctions are never followed.
- Folders are held open while being emptied, so they can't be swapped for a link to a system folder.
- Temp files newer than 24 hours, files in use, and caches of running apps are skipped.
- Project folders qualify only next to a `package.json` or `Cargo.toml`. `node_modules` also needs a lockfile.
- No registry cleaning and no RAM "boosting".

Deleted files do not go to the Recycle Bin.

This is a summary. [agent.md](agent.md) is the source of truth for how Sweep works and is built.

## Install and uninstall

There is no installer. Download `sweep.exe` from the Releases page and run it.

To uninstall, delete `sweep.exe` and the folder `%LOCALAPPDATA%\Sweep`, which holds only the history of how much was freed.
Startup apps you turned off stay off. Turn them back on in Sweep first, or later in Task Manager.
If you turned hibernation off, turn it back on from Tools.

## Changes Sweep can make to your PC

Only when you click, and never on its own: delete the files you ticked (after a confirmation), turn startup apps on or off,
and open Windows' own tools, which ask for administrator permission when needed.

## Privacy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.
Sweep has no telemetry, accounts or update checks. "Prune pnpm store" and the Windows repair tool run other programs, which may connect to their own servers.

## Code signing policy

Releases are **not signed yet**, so Windows may show a warning. Each release includes a SHA-256 checksum.
Releases are built from this repository by GitHub Actions.

- Committers and reviewers: the repository owner
- Approvers: the repository owner

## Build

Needs Windows, [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools.

    cargo test
    cargo build --release

To publish a release, set `version` in `Cargo.toml`, build once so `Cargo.lock` updates, commit, then push a matching tag such as `v0.1.0`.

## License

[MIT](LICENSE)
