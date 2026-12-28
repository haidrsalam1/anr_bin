#!/bin/bash
# Builds everything in dist/: the AppImage, and dist/repo with packages for pacman, apt and dnf.
# Needs only podman and curl. Run as a normal user.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
grep -qx "pkgver=$version" packaging/PKGBUILD || { echo "PKGBUILD does not have version $version" >&2; exit 1; }
work=$PWD/target/appimage
run() { podman run --rm --userns=keep-id -e HOME=/tmp -v "$PWD:/src:ro" -v "$work:/out" "$@"; }

packaging/appimage/build.sh
run anr_bin-build bash /src/packaging/linux/packages.sh "$version"
podman build -t anr_bin-build-arch -f packaging/arch/Containerfile packaging/arch
run anr_bin-build-arch bash /src/packaging/arch/package.sh

rm -rf dist/repo
cp -r "$work/packages-out" dist/repo
find dist -type f | sort
