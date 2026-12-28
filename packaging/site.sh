#!/bin/bash
# site.sh <address>: adds to dist/repo a page with instructions and the settings for each package manager.
# The address is where dist/repo will be served, for example https://name.github.io/anr_bin
set -euo pipefail
url=${1%/}
case $url in https://*|http://127.0.0.1*|file:///*) ;; *) echo "not an https address: $url" >&2; exit 1 ;; esac
case $url in *[!A-Za-z0-9:/._~-]*) echo "unexpected character in the address" >&2; exit 1 ;; esac
cd "$(dirname "$0")/../dist/repo"

cat > anr_bin.conf <<CONF

[anr_bin]
SigLevel = Optional TrustAll
Server = $url/arch
CONF
echo "deb [trusted=yes] $url/debian ./" > anr_bin.list
cat > anr_bin.repo <<REPO
[anr_bin]
name=anr_bin
baseurl=$url/fedora
enabled=1
gpgcheck=0
REPO
cp ../../packaging/io.github.anr_manager.AnrManager.svg icon.svg
cat > index.html <<HTML
<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Install anr_bin</title>
<link rel="icon" href="icon.svg">
<style>
:root { color-scheme: light dark; }
body { font: 1rem/1.6 system-ui, sans-serif; max-width: 46rem; margin: 3rem auto; padding: 0 1rem; }
pre { padding: .9rem 1rem; overflow-x: auto; border: 1px solid #8886; border-radius: .5rem; background: #8881; }
h2 { margin-top: 2.2rem; }
</style>
</head>
<body>
<h1>Install anr_bin</h1>
<p>Installs and manages Apex Neural Rendering frame generation for PC games on Linux (x86_64).
Not made by or affiliated with Apex Compute.</p>
<h2>Arch Linux</h2>
<pre>curl -fsSL $url/anr_bin.conf | sudo tee -a /etc/pacman.conf
sudo pacman -Syu anr_bin</pre>
<p>Run the first line only once.</p>
<h2>Debian, Ubuntu</h2>
<pre>curl -fsSL $url/anr_bin.list | sudo tee /etc/apt/sources.list.d/anr_bin.list
sudo apt update
sudo apt install anr-bin</pre>
<h2>Fedora, Red Hat</h2>
<pre>curl -fsSL $url/anr_bin.repo | sudo tee /etc/yum.repos.d/anr_bin.repo
sudo dnf install anr_bin</pre>
<p>Start it with <code>anr_bin</code> or from the application menu.</p>
<p>The packages are not signed, so the settings above turn the signature check off for this repository.
They are protected only by the encrypted connection to this site.</p>
</body>
</html>
HTML
echo "dist/repo is ready to be served at $url"
