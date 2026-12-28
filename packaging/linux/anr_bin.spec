# Built by packages.sh from a finished directory tree (%%{tree}).
Name:           anr_bin
Version:        %{app_version}
Release:        1
Summary:        Install and manage Apex Neural Rendering frame generation for PC games
License:        GPL-3.0-or-later
URL:            https://github.com/haidrsalam1/anr_bin
BuildArch:      x86_64
Requires:       /bin/sh ca-certificates fontconfig
Recommends:     hwdata
# The libraries are private to the app: they must neither be offered to nor required from the system.
AutoReqProv:    no
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
%global _rpmformat 4

%description
Installs, updates, verifies and removes ANR frame generation in games from Steam, Lutris, Heroic and
Bottles, with recovery points. Includes the libraries it needs.

%install
cp -a %{tree}/. %{buildroot}/

%files
%defattr(-,root,root)
/usr/bin/anr_bin
/usr/lib/anr_bin
/usr/share/applications/*.desktop
/usr/share/icons/hicolor/scalable/apps/*.svg
%doc /usr/share/doc/anr_bin
