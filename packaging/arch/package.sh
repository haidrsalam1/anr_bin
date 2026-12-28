#!/bin/bash
# Runs inside the Arch container: /src is the source (read-only), /out the build directory.
set -euo pipefail
export CARGO_HOME=/out/arch-cargo BUILDDIR=/out/makepkg SRCDEST=/out/makepkg PKGDEST=/out/packages-out/arch
rm -rf "$PKGDEST"
mkdir -p "$BUILDDIR" "$PKGDEST"
cd /src/packaging
makepkg -f
cd "$PKGDEST"
repo-add anr_bin.db.tar.gz ./*.pkg.tar.zst
# repo-add makes links, which not every web server follows.
for name in db files; do
    rm "anr_bin.$name"
    cp "anr_bin.$name.tar.gz" "anr_bin.$name"
done
