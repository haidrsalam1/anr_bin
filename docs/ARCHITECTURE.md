# Architecture

Two crates:

* `anr-core`: all logic, no GTK. Every root (home, XDG, `/proc`, `/sys`) is injected through `Paths`.
* `anr-manager` (the program `anr_bin`): GTK4 / libadwaita / Relm4 interface. It sends requests to the core on a Tokio runtime.

| Module | Responsibility |
|---|---|
| `paths`, `settings`, `error`, `logging` | locations, `settings.toml`, `Error`, log files |
| `model` | `Game`, `LauncherEntry`, `CompatTool` |
| `fsutil` | atomic writes, hashing, case-insensitive lookup |
| `vdf`, `yaml_edit`, `overrides` | lossless config edits and `WINEDLLOVERRIDES` merging |
| `launchers::{steam,lutris,heroic,bottles}` | one `LauncherAdapter` each |
| `exe`, `discovery` | executable ranking; merging, cache, manual games |
| `releases`, `package` | GitHub, resumable downloads, checksums; safe extraction |
| `optiscaler`, `gpu`, `compat` | detection and the compatibility report |
| `platform` | everything that differs between Linux and Windows |
| `bench` | measures a running game and compares results (Linux only) |
| `process` | running games and launchers |
| `installer` | runs the official scripts, verifies what they did |
| `backup`, `state` | recovery points; installs, activity |
| `engine` | install, update, remove, restore, verify, crash recovery |

## Decisions

* **Official installer is the source of truth.** The app runs `sh install.sh <dir>` with an argument array and verifies
  the outcome against the package. It never copies ANR files itself.
* **Lossless edits.** VDF and YAML are changed by minimal text edits, then parsed again: the result must equal the old
  document plus exactly the intended change, or nothing is written. Re-serialising YAML from Rust could turn a quoted
  date into a timestamp for PyYAML.
* **One game, several launchers.** Entries with the same executable folder merge into one `Game`; an install configures
  each launcher.
* **Transactions.** A journal is written before the first change. Any failure restores the files and launcher configs.
  A journal found at startup means the app died mid-way, and it is rolled back.
* **Recovery points are immutable.** Each operation creates a new one with its own id; files are read-only. Restoring
  first saves the current state.
* **Launcher must be closed**, because Steam and Heroic overwrite their files. The user can instead choose to set the
  option by hand; the result then says so and does not claim it is configured.
* **Windows needs no launch setting.** It loads a DLL from the game's folder by itself, so `DLL_OVERRIDES` is false there
  and no launcher settings are touched. The official `install.ps1` is run with Windows' own PowerShell. Only Steam is
  searched.
* **Refuse rather than guess**: unknown OptiScaler layout, custom `OptiDllPath`, foreign `dxgi.dll`, scripts in launch
  options, ambiguous executable.

## Dependencies

`tokio`, `reqwest` (rustls), `zip`, `sha2`, `serde` + `serde_json` (key order preserved), `toml`, `rusqlite` (system
SQLite, read-only), `tracing`. `serde_yaml_ng` is the maintained fork of the archived `serde_yaml`, used only to parse.
The VDF reader is our own because no crate reports byte positions, which lossless edits need; tests compare it with
`keyvalues-parser`.

## Security

No root, no shell strings. Paths containing quotes, backslashes or control characters are refused, since the official
scripts write them into JSON unescaped. Archives are checked for traversal, links, duplicates and size. Scripts run only
from a package whose SHA-256 matched, extracted fresh for that run, with a minimal environment.

## Interface

`app` holds the state, messages and background work; `pages` builds the visible page from the state each time it changes;
`dialogs` asks and reports; `widgets` has small helpers. One operation runs at a time, guarded in the window and by a lock
file. The window cannot be closed while one runs.

## Tests

All tests use a temporary home with mock launchers (`crates/anr-core/tests/common`). The mock installer scripts have the
documented effects of the official ones. `tests/official.rs` runs the real packages from GitHub on mock games.

## AppImage

`packaging/appimage/build.sh` builds in a Debian container and packs the app with every library it needs, including
the C library and its loader, so the version on the host does not matter (musl hosts work too). Consequences:

* `AppRun` starts the app through the bundled loader and does not set `LD_LIBRARY_PATH`, so the official installers and
  the file manager run with the libraries of the host. `pages.rs` also takes the other variables back out.
* Graphics drivers of the host are not loaded, as they may need a different C library: GTK draws with Cairo.
* The base must have a recent GTK. 4.18 crashes on Wayland compositors with version 6 of the dmabuf protocol.
* The AppImage runtime is pinned by checksum. The libraries are the current ones of Debian forky, so builds at
  different times differ.

## Packages

`packaging/build-all.sh` makes the AppImage, the packages and a repository for each package manager, all in containers, so
no path of the builder's machine ends up in them. `packaging/site.sh` adds the install page. The Arch package uses the GTK of the system. The `.deb` and `.rpm` hold the directory of the AppImage in `/usr/lib/anr_bin`, because
stable releases of those distributions have a GTK that is too old. The app was called ANR Manager before; its data
folders keep the name `anr-manager`, so that recovery points of existing users are found.
