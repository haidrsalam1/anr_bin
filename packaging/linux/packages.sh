#!/bin/bash
# Runs inside the build container after appimage/assemble.sh: packs its AppDir as .deb and .rpm.
set -euo pipefail
version=$1
id=io.github.anr_manager.AnrManager
cd /src/packaging

tree=/out/tree
rm -rf "$tree" /out/packages-out
mkdir -p "$tree/usr/lib" /out/packages-out/{debian,fedora}
cp -a /out/AppDir "$tree/usr/lib/anr_bin"
rm "$tree/usr/lib/anr_bin/"{.DirIcon,"$id.desktop","$id.svg"}
install -Dm755 linux/anr_bin "$tree/usr/bin/anr_bin"
install -Dm644 "$id.desktop" -t "$tree/usr/share/applications"
install -Dm644 "$id.svg" -t "$tree/usr/share/icons/hicolor/scalable/apps"
install -Dm644 ../README.md ../LICENSE -t "$tree/usr/share/doc/anr_bin"
chmod -R u=rwX,go=rX "$tree"

rpmbuild -bb --define "_topdir /out/rpmbuild" --define "_rpmdir /out/packages-out" --define "_rpmfilename fedora/%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}.rpm" \
    --define "app_version $version" --define "tree $tree" linux/anr_bin.spec

# Debian does not allow "_" in package names; the command is anr_bin there too.
mv "$tree/usr/share/doc/anr_bin" "$tree/usr/share/doc/anr-bin"
mv "$tree/usr/share/doc/anr-bin/LICENSE" "$tree/usr/share/doc/anr-bin/copyright"
mkdir "$tree/DEBIAN"
cat > "$tree/DEBIAN/control" <<CONTROL
Package: anr-bin
Version: $version-1
Architecture: amd64
Maintainer: anr_bin developers <anr_bin@localhost>
Homepage: https://github.com/haidrsalam1/anr_bin
Installed-Size: $(du -sk "$tree/usr" | cut -f1)
Depends: ca-certificates, fontconfig
Recommends: pci.ids
Section: games
Priority: optional
Description: Install and manage ANR frame generation for PC games
 Installs, updates, verifies and removes Apex Neural Rendering frame generation
 in games from Steam, Lutris, Heroic and Bottles, with recovery points.
 Includes the libraries it needs. The command is anr_bin.
CONTROL
# xz: dpkg of Debian 11 cannot read zstd.
dpkg-deb --root-owner-group -Zxz --build "$tree" "/out/packages-out/debian/anr-bin_$version-1_amd64.deb"

# The indexes that let apt and dnf install by name.
cd /out/packages-out/debian
dpkg-scanpackages --multiversion . > Packages
gzip -k9 Packages
apt-ftparchive -o APT::FTPArchive::Release::Label=anr_bin release . > /out/Release
mv /out/Release .
createrepo_c --general-compress-type=gz /out/packages-out/fedora
