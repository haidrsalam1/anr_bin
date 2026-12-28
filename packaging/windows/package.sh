#!/bin/bash
# shellcheck disable=SC2016  # $INSTDIR in the list is for the installer
# Runs in the container: builds the program for Windows, collects what it needs, and makes the installer and a ZIP.
set -euo pipefail
win=/win/ucrt64
app=io.github.anr_manager.AnrManager
tool=x86_64-w64-mingw32ucrt
work=$(mktemp -d)
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
out=$work/files
mkdir -p "$out/bin" "$out/share/icons/hicolor/scalable/apps"

# Icon and version of the program
svg=packaging/$app.svg
for size in 16 24 32 48 64 128 256; do rsvg-convert -w $size -h $size "$svg" -o "$work/$size.png"; done
magick "$work"/{16,24,32,48,64,128,256}.png "$out/anr_bin.ico"
cat > "$work/app.rc" <<RC
1 ICON "$out/anr_bin.ico"
1 VERSIONINFO
FILEVERSION ${version//./,},0
PRODUCTVERSION ${version//./,},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "anr_bin"
      VALUE "FileVersion", "$version"
      VALUE "ProductName", "anr_bin"
      VALUE "ProductVersion", "$version"
      VALUE "LegalCopyright", "GPL-3.0-or-later"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
RC
mkdir -p /target
$tool-windres "$work/app.rc" /target/app.o

export CARGO_TARGET_DIR=/target CARGO_HOME=/target/cargo-home
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=$tool-gcc
export CC_x86_64_pc_windows_gnu=$tool-gcc CXX_x86_64_pc_windows_gnu=$tool-g++ AR_x86_64_pc_windows_gnu=$tool-ar
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_LIBDIR=$win/lib/pkgconfig:$win/share/pkgconfig
export PKG_CONFIG_SYSROOT_DIR=/win
target=(--locked --target x86_64-pc-windows-gnu)
if [ "${1:-}" = check ]; then exec cargo clippy "${target[@]}" --workspace --all-targets -- -D warnings; fi
cargo rustc --release "${target[@]}" -p anr-manager --bin anr_bin -- -Clink-arg=/target/app.o
# The tests, to be run on Windows.
rm -rf /target/tests && mkdir /target/tests
cargo test --release --no-run "${target[@]}" -p anr-core --test windows --lib --message-format json |
    python3 -Ic 'import json, sys
for line in map(json.loads, sys.stdin):
    if line.get("executable"): print(line["target"]["name"], line["executable"])' |
    while read -r name file; do cp "$file" "/target/tests/$name.exe"; done
ls /target/tests
cp /target/x86_64-pc-windows-gnu/release/anr_bin.exe "$out/bin/"

# The DLLs that it needs, and the ones that those need. Everything else belongs to Windows.
todo=("$out/bin/anr_bin.exe")
while [ ${#todo[@]} -gt 0 ]; do
    file=${todo[-1]}; unset 'todo[-1]'
    while read -r dll; do
        if [ -e "$win/bin/$dll" ] && [ ! -e "$out/bin/$dll" ]; then
            cp "$win/bin/$dll" "$out/bin/"
            todo+=("$out/bin/$dll")
        elif [ ! -e "$win/bin/$dll" ]; then echo "$dll" >> "$work/system.txt"
        fi
    done < <($tool-objdump -p "$file" | sed -n 's/^\s*DLL Name: //p')
done
echo "From Windows:"; sort -fu "$work/system.txt" | tr '\n' ' '; echo

mkdir -p "$out/share/glib-2.0/schemas" "$out/share/icons/Adwaita"
cp "$win"/share/glib-2.0/schemas/org.gtk.gtk4.*.xml "$out/share/glib-2.0/schemas/"
glib-compile-schemas "$out/share/glib-2.0/schemas"
rm "$out"/share/glib-2.0/schemas/*.xml
cp "$win/share/icons/Adwaita/index.theme" "$out/share/icons/Adwaita/"
cp -R "$win/share/icons/Adwaita/symbolic" "$out/share/icons/Adwaita/"
cp "$win/share/icons/hicolor/index.theme" "$out/share/icons/hicolor/"
cp "$svg" "$out/share/icons/hicolor/scalable/apps/"
cp LICENSE "$out/LICENSE.txt"
cp -R "$win/share/licenses" "$out/share/licenses"
cp /win/packages.txt "$out/share/licenses/packages.txt"

# Deletes the installed files one by one, then the folders that are empty.
{
    (cd "$out" && find . -type f -printf '%P\n') | sort | sed 's|/|\\|g; s|\$|$$|g; s|.*|Delete "$INSTDIR\\&"|'
    (cd "$out" && find . -mindepth 1 -type d -printf '%P\n') | sort -r | sed 's|/|\\|g; s|\$|$$|g; s|.*|RMDir "$INSTDIR\\&"|'
} > "$work/files.nsh"
makensis -V2 -WX "-DVERSION=$version" "-DNUMBER=$version.0" "-DFILES=$out" "-DLIST=$work/files.nsh" \
    "-DOUT=/dist/anr_bin-Setup.exe" packaging/windows/installer.nsi
name=anr_bin-$version-windows-x64
mv "$out" "$work/$name"
rm -f "/dist/$name.zip"
(cd "$work" && python3 -I -m zipfile -c "/dist/$name.zip" "$name")
(cd /dist && sha256sum anr_bin-Setup.exe "$name.zip" | tee SHA256SUMS-windows)
