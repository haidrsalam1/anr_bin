#!/bin/bash
# Builds dist/anr_bin-Setup.exe and dist/anr_bin-<version>-windows-x64.zip in a container.
set -euo pipefail
cd "$(dirname "$0")/../.."
podman build -t anr_bin-build-windows -f packaging/windows/Containerfile packaging/windows
mkdir -p dist target/windows
podman run --rm -v "$PWD:/src:ro" -v "$PWD/dist:/dist" -v "$PWD/target/windows:/target" -w /src \
    anr_bin-build-windows bash packaging/windows/package.sh
