#!/bin/bash
# Runs inside the build container: /src is the source (read-only), /out the build directory.
set -euo pipefail
id=io.github.anr_manager.AnrManager
arch=x86_64-linux-gnu
export CARGO_HOME=/out/cargo CARGO_TARGET_DIR=/out/target
cd /src
cargo test --release --locked --workspace
cargo build --release --locked

app=/out/AppDir
rm -rf "$app"
lib=$app/usr/lib
install -Dm755 "$CARGO_TARGET_DIR/release/anr_bin" "$app/usr/bin/anr_bin"
install -Dm755 packaging/appimage/AppRun "$app/AppRun"
install -Dm644 "packaging/$id.desktop" "$app/usr/share/applications/$id.desktop"
install -Dm644 "packaging/$id.svg" "$app/usr/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 LICENSE "$app/usr/share/doc/anr_bin/LICENSE"
ln -s "usr/share/applications/$id.desktop" "usr/share/icons/hicolor/scalable/apps/$id.svg" "$app/"
ln -s "$id.svg" "$app/.DirIcon"

# Every library the app and the SVG image loader need, and the program loader itself.
mkdir -p "$lib/gio-modules"
install -m755 packaging/appimage/launch-desktop "$lib/"
svg=$(find "/usr/lib/$arch/gdk-pixbuf-2.0" -name 'libpixbufloader*svg.so')
[ -f "$svg" ]
{ ldd "$app/usr/bin/anr_bin"; ldd "$svg"; } | awk '$2 == "=>" { print $3 }' | sort -u > /out/libraries
cp -L $(cat /out/libraries) "$svg" "$lib/"
# These are opened by name when a host's name service configuration asks for them.
cp -L /lib/$arch/libnss_{files,dns}.so.2 /lib/$arch/libresolv.so.2 "$lib/"
cp -L "/lib/$arch/ld-linux-x86-64.so.2" "$lib/"
chmod 755 "$lib/ld-linux-x86-64.so.2"

# Without its directory, the image loader is found through the library path wherever the image is mounted.
"/usr/lib/$arch/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders" "$svg" | sed "s|\"/.*/\(libpixbufloader[^\"]*\)\"|\"\1\"|" > "$lib/pixbuf-loaders.cache"
grep -q '^"libpixbufloader' "$lib/pixbuf-loaders.cache"

# Settings GTK reads, and the icons it shows.
mkdir -p "$app/usr/share/glib-2.0/schemas" "$app/usr/share/icons"
cp /usr/share/glib-2.0/schemas/org.gtk.gtk4.*.xml "$app/usr/share/glib-2.0/schemas/"
glib-compile-schemas --strict "$app/usr/share/glib-2.0/schemas"
cp -r /usr/share/icons/Adwaita "$app/usr/share/icons/"
rm -rf "$app/usr/share/icons/Adwaita/cursors"
# GTK recognises SVG images with this database, which a minimal host may not have.
install -Dm644 /usr/share/mime/mime.cache "$app/usr/share/mime/mime.cache"

# The licences of everything that is included.
for file in $(cat /out/libraries) "$svg" "/usr/lib/$arch/ld-linux-x86-64.so.2"; do
    dpkg -S "$(realpath "$file")" 2>/dev/null || dpkg -S "*/$(basename "$(realpath "$file")")"
done | sed 's/:.*//' | sort -u > /out/packages
printf '%s\n' adwaita-icon-theme shared-mime-info >> /out/packages
while read -r package; do
    install -Dm644 "/usr/share/doc/$package/copyright" "$app/usr/share/doc/$package/copyright"
done < /out/packages

mksquashfs "$app" /out/image.squashfs -all-root -noappend -no-progress -comp zstd -Xcompression-level 19 -b 256K
