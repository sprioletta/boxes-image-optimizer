#!/usr/bin/env bash
set -Eeuo pipefail

if command -v xdg-user-dir >/dev/null 2>&1; then
    desktop_dir="$(xdg-user-dir DESKTOP 2>/dev/null || true)"
else
    desktop_dir=""
fi

if [[ -z "$desktop_dir" ]]; then
    desktop_dir="$HOME/Desktop"
fi

source_file="/usr/share/applications/io.github.sprioletta.BoxesImageOptimizer.desktop"
target_file="$desktop_dir/io.github.sprioletta.BoxesImageOptimizer.desktop"

if [[ ! -f "$source_file" ]]; then
    printf 'Application launcher not found: %s\n' "$source_file" >&2
    exit 1
fi

mkdir -p "$desktop_dir"
install -m 755 "$source_file" "$target_file"

if command -v gio >/dev/null 2>&1; then
    gio set "$target_file" metadata::trusted true 2>/dev/null || true
fi

printf 'Desktop shortcut created: %s\n' "$target_file"
printf '%s\n' 'GNOME requires a desktop-icons extension (for example Desktop Icons NG) to display desktop launchers.'
