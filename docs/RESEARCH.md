# Phase 0 research

Researched 2026-12-28. Everything under "Verified" was read from the official repository, the published packages, or the
source/config files of the launcher versions installed on the development machine. No installed game was modified.

## Development machine

| Item | Value |
|---|---|
| Distribution | EndeavourOS (Arch), kernel 7.3.9 |
| Rust | rustc / cargo 1.101.0, clippy and rustfmt present (distribution package, no rustup) |
| GTK | gtk4 4.24.2, libadwaita 1.10.0 |
| Steam | native package, data in `~/.local/share/Steam`, one library, 9 `userdata` directories, 1 remembered login |
| Lutris | 0.5.23, native, data in `~/.local/share/lutris` |
| Heroic | 2.22.4, Flatpak |
| Bottles | 67.6, Flatpak, no bottles created |
| GPU | NVIDIA GeForce GTX 1650 Ti Mobile (10de:1f95), driver 620.85.02. GTX 16 series: on the official list |
| Existing ANR | Two installs made by hand with the Full package (`nr_fg_install.json` present), plus games with a foreign OptiScaler |

The app must therefore recognise installs it did not make.

## ANR: verified

Release at research time: `FG-V.B20` (2026-11-19). Every release has `prerelease=false` although the product is called
"Beta", so GitHub's flag is the only machine-readable channel distinction.

* Assets per release: `anr-fg-<ver>-full.zip`, `anr-fg-<ver>-addon.zip`, `SHA256SUMS.txt`, plus sources, test kits and
  `nr-record` with **its own** `nr-record-*-SHA256SUMS.txt`. Older releases also have `-integrated.zip`.
* `SHA256SUMS.txt` is `<sha256>  <file name>` per line. The GitHub API also publishes a `digest` per asset; both matched
  the downloaded B20 files. Checksums share the origin of the packages: they prove integrity, not authorship.
* Each package has `nr_fg_package.json` with `version`, `kind` (`full`/`addon`) and `signing.files` (path to SHA-256).

### Full installer (`install.sh <exe folder> [dxgi.dll|winmm.dll|version.dll]`)

* Refuses if there is no `.exe`, a game `.exe` is running (`pgrep -f`), or `OptiScaler/` exists without its record.
* Chooses `dxgi.dll`, or `winmm.dll` when the largest `.exe` names `vulkan-1.dll` and no DXGI/D3D11/D3D12 DLL.
* Backs up an existing file of that name and `OptiScaler.ini` in `OptiScaler/nr_fg_backup`, then **overwrites** them.
* Writes `OptiScaler/nr_fg_install.json`: `{"originals": {...}, "proxy": "dxgi.dll"}`. The ANR version is not recorded.
* On update it keeps `nr_fg.ini` but replaces `OptiScaler.ini`, so OptiScaler settings changed by the user are lost.
* Prints `Steam: ... WINEDLLOVERRIDES="dxgi=n,b" %command%`.

### Full uninstaller

Restores the originals, then removes the whole `OptiScaler/` directory, including anything else placed there.

### Addon installer

* Needs `OptiScaler.ini`. Target is `[Libraries] OptiDllPath`, else `OptiScaler/`, else the game folder, plus
  `custom/Apex Neural Rendering FG`.
* Sets `FGInput=nvngxfg`, `FGNvngxReplacement=Apex Neural Rendering FG`, `DisableHudless=false`; records the old values.
* Prints **no** launch option: the user's OptiScaler already needs one.
* Needs an OptiScaler that knows `FGNvngxReplacement`. It does not check this.

### Supported GPUs (official list)

NVIDIA RTX 20/30/40/50 and GTX 16; AMD RX 5000/6000/7000/9000 and Steam Deck; Intel Arc A and B.

### In-game step

The user must enable DLSS frame generation in the game. The app cannot do this; it says so after installing.

## Launchers: verified

### Steam

* Libraries: `steamapps/libraryfolders.vdf`. Games: `appmanifest_<id>.acf`. Prefix: `steamapps/compatdata/<id>/pfx`.
* Tool per game: `config/config.vdf`, `CompatToolMapping`, key `0` is the default.
* Launch options: `userdata/<account>/config/localconfig.vdf`, `UserLocalConfigStore/Software/Valve/Steam/apps/<id>`.
  The key is spelled `apps` or `Apps`: VDF keys are case-insensitive.
* `<account>` = SteamID64 - 76561197960265728; the active account comes from `loginusers.vdf`.
* A running Steam holds this file in memory and overwrites it, so it can only be edited while Steam is closed.
* `appcache/appinfo.vdf` (which names the launch executable) was absent here, so executables are found by scanning.
* Real launch options seen: wrapper scripts, `#` comments hiding `%command%`, arguments without `%command%`, and prose.

### Lutris 0.5.23

* `pga.db` table `games`, and `games/<configpath>.yml` under `~/.config/lutris` if it exists, else the data directory.
* **`system.env.WINEDLLOVERRIDES` has no effect** for Wine games: `runners/wine.py` `get_env` assigns the variable from
  `wine.overrides` afterwards. The working setting is `wine: overrides: {dxgi: n,b}`.
* Levels merge shallowly: a game-level `overrides` map **replaces** the runner-level one, which must be copied first.

### Heroic 2.22.4

* Installed games: `legendaryConfig/legendary/installed.json`, `gog_store/installed.json`,
  `nile_config/nile/installed.json`, `sideload_apps/library.json`.
* Settings: `GamesConfig/<app>.json`, `<app>.enviromentOptions` (their spelling), a list of `{key, value}`.
* A game-level list **replaces** the global `defaultSettings.enviromentOptions`, which must be copied first.
* Settings are cached in memory and written back whole, so Heroic must be closed.

### Bottles 67.6

* `bottles/<name>/bottle.yml`; other location through `data.yml` `custom_bottles_path`.
* Per program: `External_Programs.<id>.environment.WINEDLLOVERRIDES`, joined with Bottles' own overrides using `;`.
* Programs found only through `.lnk` shortcuts have no record, so there is nowhere to store a per-program setting.
* New umu library: `umu/games/<uuid>/game.yml`, a separate versioned schema.
* With DXVK disabled Bottles appends `dxgi=b`, which contradicts ANR's override.

## Limits and unknowns

* ANR documents Linux only with Proton (and Steam's launch options). Lutris, Heroic and Bottles are therefore shown as
  "Partially compatible": the configuration mechanism is verified in source and tests, not in a running game.
* A game's rendering API cannot be proven before launch. DLL names in the `.exe` are reported as evidence.
* No launcher states which `.exe` renders. In Unreal games ANR belongs beside `*-Win64-Shipping.exe`, not the small
  starter `.exe` in the root. Ambiguous cases are given to the user.
* Injecting DLLs into a game with anti-cheat can lead to a ban. The app detects common anti-cheat files and warns.
* The version of an ANR install made outside the app is known only if its provider DLL matches a verified package.
