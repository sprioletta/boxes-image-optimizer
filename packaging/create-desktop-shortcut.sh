#!/usr/bin/env bash
set -euo pipefail

desktop_dir="$(xdg-user-dir DESKTOP 2>/dev/null || true)"
if [[ -z "${desktop_dir}" ]]; then
    desktop_dir="${HOME}/Desktop"
fi

if [[ ! -d "${desktop_dir}" ]]; then
    mkdir -p "${desktop_dir}"
fi

source_file="/usr/share/applications/io.github.sprioletta.BoxesImageOptimizer.desktop"
target_file="${desktop_dir}/io.github.sprioletta.BoxesImageOptimizer.desktop"

if [[ ! -f "${source_file}" ]]; then
    printf 'Application launcher not found: %s\n' "${source_file}" >&2
    exit 1
fi

install -m 755 "${source_file}" "${target_file}"

if command -v gio >/dev/null 2>&1; then
    gio set "${target_file}" metadata::trusted true 2>/dev/null || true
fi

printf 'Desktop shortcut created: %s\n' "${target_file}"
printf '%s\n' 'If GNOME does not show desktop icons, enable a desktop-icons extension such as Desktop Icons NG.'
