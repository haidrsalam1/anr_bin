# anr_bin

A native Linux app (Rust, GTK4, libadwaita) that installs, updates, verifies and removes
[Apex Neural Rendering frame generation](https://github.com/apex-compute/ANR) for games from Steam, Lutris, Heroic and
Bottles. It is not made by or affiliated with Apex Compute.

![Dashboard](docs/images/dashboard.png)

## What it does

* Finds games of all four launchers, native and Flatpak, and folders you add by hand.
* Shows for each game what is known about its compatibility, and says so when something is not known.
* Chooses the Full package, or the Addon package if the game already has OptiScaler.
* Downloads from the official GitHub releases, checks the SHA-256 and runs the **official** install script.
* Adds the launch setting the script asks for and keeps your own launch options.
* Makes a recovery point before every change. If a step fails, files and launcher settings go back to how they were.
* Never needs root.

## Install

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

1. Close the game and its launcher. Steam and Heroic overwrite their settings when they close.
2. Open the game under **My Games** and choose **Install**.
3. Start the game and turn on **DLSS frame generation** in its settings. ANR takes its place.

If the launcher must stay open, choose **Set it by hand**: the app then shows the launch setting for you to enter.

If another mod already uses `dxgi.dll` or `winmm.dll`, choose a free name under **Load as**.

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

### Packages and releases

`packaging/build-all.sh` builds all packages into `dist/` and needs only podman and curl. To release a version:

1. Raise the version in `Cargo.toml` and `pkgver` in `packaging/PKGBUILD`, run `cargo check`, and push.
2. On GitHub, open Actions → Release → Run workflow.

This builds everything, puts the repositories and the install page on GitHub Pages, and creates the release. It needs
Settings → Pages → Source set to "GitHub Actions" once.

## Licence

GPL-3.0-or-later. ANR and OptiScaler have their own licences and are downloaded, not included.
