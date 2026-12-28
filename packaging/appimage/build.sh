#!/bin/bash
# Builds dist/anr_bin-<version>-x86_64.AppImage. Needs podman and curl; run as a normal user.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
work=$PWD/target/appimage
mkdir -p "$work" dist

# The small program at the start of every AppImage that mounts the rest. The checksum pins it.
runtime=$work/runtime-20251108
sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
if [ ! -f "$runtime" ]; then
    curl -fsSL --proto '=https' -o "$runtime.part" \
        https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
    mv "$runtime.part" "$runtime"
fi
echo "$sum  $runtime" | sha256sum --check --quiet

podman build -t anr_bin-build -f packaging/appimage/Containerfile packaging/appimage
# As a normal user: root could write to read-only files, which the tests check.
podman run --rm --userns=keep-id -v "$PWD:/src:ro" -v "$work:/out" anr_bin-build bash /src/packaging/appimage/assemble.sh

out=dist/anr_bin-$version-x86_64.AppImage
cat "$runtime" "$work/image.squashfs" > "$out.part"
chmod 755 "$out.part"
mv "$out.part" "$out"
ls -lh "$out"
