# anr_bin

A native app for Linux and Windows (Rust, GTK4, libadwaita) that installs, updates, verifies and removes
[Apex Neural Rendering frame generation](https://github.com/apex-compute/ANR) for games from Steam, and on Linux also from
Lutris, Heroic and Bottles. It is not made by or affiliated with Apex Compute.

![Dashboard](docs/images/dashboard.png)

## What it does

* Finds games of all four launchers, native and Flatpak, and folders you add by hand.
* Shows for each game what is known about its compatibility, and says so when something is not known.
* Chooses the Full package, or the Addon package if the game already has OptiScaler.
* Downloads from the official GitHub releases, checks the SHA-256 and runs the **official** install script.
* Adds the launch setting the script asks for and keeps your own launch options.
* Makes a recovery point before every change. If a step fails, files and launcher settings go back to how they were.
* Never needs root or administrator rights.

## Install on Windows

Needs 64-bit Windows 10 or 11. Download `anr_bin-Setup.exe` from the newest **Windows** entry of the
[releases page](https://github.com/haidrsalam1/anr_bin/releases) and start it. It installs for your account only and
needs no administrator rights. A newer version replaces the old one; Settings → Apps removes it. The ZIP file is the same
program without an installer: start `bin\anr_bin.exe`.

* The files are not signed, so Windows SmartScreen may warn about an unknown publisher. `SHA256SUMS-windows` has their
  checksums: `Get-FileHash anr_bin-Setup.exe`.
* It finds Steam games. Add the folder of any other game by hand. No launch setting is needed on Windows.
* ANR's OptiScaler needs the Microsoft Visual C++ 2015-2022 Redistributable (x64). The installer and the app say so if it
  is missing.
* Removing anr_bin leaves ANR in your games. Remove it there first if you do not want it any more.
* Settings are in `%APPDATA%\anr-manager`; recovery points, logs and downloads are in `%LOCALAPPDATA%\anr-manager`.
* Every build is installed on a Windows Server of GitHub, where ANR's official package is installed in, repaired in and
  removed from mock games. It was not tried with a real game on Windows yet.

## Install on Linux

The commands for pacman, apt and dnf are on **https://haidrsalam1.github.io/anr_bin**. After that, updates come with the
updates of the system. The command is `anr_bin`; the Debian package is called `anr-bin`, as Debian does not allow `_` in
package names.

The same packages, and an AppImage that runs on other x86_64 distributions without installing, are on the
[releases page](https://github.com/haidrsalam1/anr_bin/releases). If the AppImage says that it cannot mount itself (no FUSE),
add `--appimage-extract-and-run`.

The packages are not signed; the repository settings turn the signature check off for this repository only.

### From source

Needs GTK 4.18, libadwaita 1.7 and Rust 1.92 or newer. For your user only:

```sh
cargo build --release
install -Dm755 target/release/anr_bin ~/.local/bin/anr_bin
install -Dm644 packaging/io.github.anr_manager.AnrManager.desktop -t ~/.local/share/applications
install -Dm644 packaging/io.github.anr_manager.AnrManager.svg -t ~/.local/share/icons/hicolor/scalable/apps
```

## Use

1. Close the game and its launcher. Steam and Heroic overwrite their settings when they close. If Steam still runs, the
   app offers to close it for you.
2. Open the game under **My Games** and choose **Install**.
3. Start the game and turn on **DLSS frame generation** in its settings. ANR takes its place.

If the launcher must stay open, choose **Set it by hand**: the app then shows the launch setting for you to enter.

If another mod already uses `dxgi.dll` or `winmm.dll`, choose a free name under **Load as**.

**The game no longer starts?** OptiScaler does not work under every name in every game. Choose **Reinstall** and another
name under **Load as**, such as `version.dll`. If that does not help, choose **Remove**; this also works while Steam runs,
with **Remove only the files**.

The Proton version matters too. With Proton build `experimental-11.0-20261221`, Dying Light 2 crashed at the start when
ANR was installed; Proton Hotfix and GE-Proton did not show this crash. The app warns about this build and
offers another installed version, for this one game only. **Put back** on the game's page returns to the old choice.

**Play** starts a Steam game and watches the first 40 seconds. If the game ends, the app says what it could observe.

**The game starts, but without ANR?** The game's page says "ANR is not loaded" when the launch setting is missing.
**Reinstall** sets it again.

**Do not use this with online games that have anti-cheat software.** Changed game files can lead to a ban.

## Where things are

| | |
|---|---|
| Settings | `~/.config/anr-manager/settings.toml` |
| Recovery points | `~/.local/share/anr-manager/backups` |
| Logs | `~/.local/share/anr-manager/logs` |
| Downloads | `~/.cache/anr-manager/downloads` |

## Known limits

* Whether frame generation works in a game can only be seen in the game. The app verifies files and settings, not frames.
* ANR documents Steam with Proton. The settings for Lutris, Heroic and Bottles follow how those launchers work and are
  tested on mock configurations, not with real games.
* Games added to Steam as "non-Steam games" are not found; add their folder by hand.
* The official installer replaces `OptiScaler.ini` when it updates the Full package. Your version stays in the recovery
  point.
* The version of an ANR installation made by hand is only known if the app has downloaded that same version.
* The AppImage draws its window without the graphics card, and may print Fontconfig warnings in a terminal when the
  system has a newer Fontconfig. Neither affects games. It was tested in containers of Ubuntu 22.04 and 24.04, Debian 12,
  Fedora 45, openSUSE Tumbleweed and Alpine 3.25 with mock games, not on full desktop installations of them.
* The packages were tested the same way on Arch, Ubuntu 22.04 and 24.04, Debian 12 and 13, Fedora 45 and AlmaLinux 9.

## Development

```sh
cargo test                                                # mock launchers and games only
cargo test -p anr-core --test official -- --ignored       # real packages from GitHub on mock games
cargo run -p anr-core --example discover                  # lists your games, changes nothing
cargo run -p anr-core --example mock_home -- /tmp/mock    # a home to try the app without risk
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/RESEARCH.md](docs/RESEARCH.md).

### Windows

`bash packaging/windows/build.sh` builds the installer and the ZIP on Linux and needs only podman. A push to the branch
`windows` builds and tests them on GitHub (`.github/workflows/windows.yml`). A tag `windows-v<version>` does the same and
adds the tested files to the release of that tag.

### Packages and releases

`packaging/build-all.sh` builds all packages into `dist/` and needs only podman and curl. To release a version:

1. Raise the version in `Cargo.toml` and `pkgver` in `packaging/PKGBUILD`, run `cargo check`, and push.
2. On GitHub, open Actions → Release → Run workflow.

This builds everything, puts the repositories and the install page on GitHub Pages, and creates the release. It needs
Settings → Pages → Source set to "GitHub Actions" once.

## Licence

GPL-3.0-or-later. ANR and OptiScaler have their own licences and are downloaded, not included.
