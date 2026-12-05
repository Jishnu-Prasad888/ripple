#!/usr/bin/env bash
# Enforces the crate boundaries from docs/ARCHITECTURE.md: the pure crates
# must never pull in USB, UI or GPU dependencies, directly or transitively.
set -euo pipefail
forbidden='^(rusb|libusb1-sys|slint|i-slint-.*|wgpu|wgpu-.*|winit|tauri|tauri-.*|wry|webkit2gtk|nusb|hantek-usb|ripple-engine|ripple-sim)$'
status=0
for crate in ripple-core ripple-dsp ripple-file; do
    hits=$(cargo tree -p "$crate" -e normal,build --prefix none --format '{p}' \
        | awk '{print $1}' | sort -u | grep -E "$forbidden" || true)
    if [[ -n "$hits" ]]; then
        echo "error: $crate depends on forbidden crate(s): $hits" >&2
        status=1
    fi
done
[[ $status -eq 0 ]] && echo "crate boundaries OK"
exit $status
